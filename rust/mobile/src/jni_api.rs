//! Pont JNI : `com.francksalem.controlmypc.net.Native`.

use std::panic::{AssertUnwindSafe, catch_unwind};

use anyhow::Result;
use jni::{
    JNIEnv,
    objects::{JByteArray, JClass, JObject, JString},
    sys::{jbyteArray, jint, jlong, jstring},
};

use crate::client;

/// Convertit erreurs et paniques Rust en IOException côté Kotlin.
fn guard<T>(env: &mut JNIEnv, default: T, f: impl FnOnce(&mut JNIEnv) -> Result<T>) -> T {
    let r = catch_unwind(AssertUnwindSafe(|| f(env))).unwrap_or_else(|_| Err(anyhow::anyhow!("Erreur interne")));
    r.unwrap_or_else(|e| {
        let _ = env.throw_new("java/io/IOException", e.to_string());
        default
    })
}

fn s(env: &mut JNIEnv, j: &JString) -> Result<String> {
    Ok(env.get_string(j)?.into())
}

macro_rules! api {
    ($name:ident ( $env:ident $(, $a:ident : $t:ty)* ) -> $r:ty = $d:expr; $body:block) => {
        #[unsafe(no_mangle)]
        pub extern "system" fn $name<'l>(mut env: JNIEnv<'l>, _c: JClass<'l> $(, $a: $t)*) -> $r {
            guard(&mut env, $d, |$env| $body)
        }
    };
}

/// Donne à la couche réseau l'accès aux serveurs DNS du téléphone.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_francksalem_controlmypc_net_Native_init<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, ctx: JObject<'l>) {
    guard(&mut env, (), |env| {
        #[cfg(target_os = "android")]
        {
            static ONCE: std::sync::Once = std::sync::Once::new();
            let vm = env.get_java_vm()?.get_java_vm_pointer() as *mut std::ffi::c_void;
            let ctx = env.new_global_ref(&ctx)?;
            ONCE.call_once(|| {
                // La référence doit rester valable toute la vie du processus.
                unsafe { cmpc_core::iroh::dns::install_android_jni_context(vm, ctx.as_obj().as_raw() as _) };
                std::mem::forget(ctx);
            });
        }
        #[cfg(not(target_os = "android"))]
        let _ = (env, ctx);
        Ok(())
    })
}

api!(Java_com_francksalem_controlmypc_net_Native_newKey(env) -> jbyteArray = std::ptr::null_mut(); {
    Ok(env.byte_array_from_slice(&cmpc_core::random_bytes::<32>())?.into_raw())
});

api!(Java_com_francksalem_controlmypc_net_Native_start(env, key: JByteArray<'l>, relay: JString<'l>) -> jstring = std::ptr::null_mut(); {
    let k: [u8; 32] = env.convert_byte_array(&key)?.try_into().map_err(|_| anyhow::anyhow!("clé invalide"))?;
    let r = s(env, &relay)?;
    let id = client::start(k, Some(&r))?;
    Ok(env.new_string(id)?.into_raw())
});

// Renvoie `id/secret/adresses` ou une erreur si le code n'est pas valable.
api!(Java_com_francksalem_controlmypc_net_Native_parseCode(env, code: JString<'l>) -> jstring = std::ptr::null_mut(); {
    let c = cmpc_core::PairCode::decode(&s(env, &code)?)?;
    let a: Vec<_> = c.addrs.iter().map(|a| a.to_string()).collect();
    Ok(env.new_string(format!("{}/{}/{}", c.id, cmpc_core::hex(&c.secret), a.join(",")))?.into_raw())
});

api!(Java_com_francksalem_controlmypc_net_Native_connect(env, id: JString<'l>, addrs: JString<'l>, timeout: jlong) -> jint = 0; {
    let (i, a) = (s(env, &id)?, s(env, &addrs)?);
    client::connect(&i, &a, timeout as u64)
});

api!(Java_com_francksalem_controlmypc_net_Native_open(env, h: jint, first: JByteArray<'l>) -> jint = 0; {
    let d = env.convert_byte_array(&first)?;
    client::open(h, &d)
});

api!(Java_com_francksalem_controlmypc_net_Native_send(env, st: jint, data: JByteArray<'l>) -> () = (); {
    let d = env.convert_byte_array(&data)?;
    client::send(st, &d)
});

api!(Java_com_francksalem_controlmypc_net_Native_recv(env, st: jint) -> jbyteArray = std::ptr::null_mut(); {
    Ok(match client::recv(st)? {
        Some(d) => env.byte_array_from_slice(&d)?.into_raw(),
        None => std::ptr::null_mut(),
    })
});

api!(Java_com_francksalem_controlmypc_net_Native_closeStream(_env, st: jint) -> () = (); {
    client::close_stream(st);
    Ok(())
});

api!(Java_com_francksalem_controlmypc_net_Native_close(_env, h: jint) -> () = (); {
    client::close(h);
    Ok(())
});

api!(Java_com_francksalem_controlmypc_net_Native_networkChanged(_env) -> () = (); {
    client::network_changed();
    Ok(())
});

// `1/<latence>` en direct, `0/<latence>` par relais, chaîne vide si coupé.
api!(Java_com_francksalem_controlmypc_net_Native_path(env, h: jint) -> jstring = std::ptr::null_mut(); {
    let t = client::path(h).map(|(d, ms, _)| format!("{}/{ms}", d as u8)).unwrap_or_default();
    Ok(env.new_string(t)?.into_raw())
});

api!(Java_com_francksalem_controlmypc_net_Native_closeReason(env, h: jint) -> jstring = std::ptr::null_mut(); {
    Ok(env.new_string(client::close_reason(h))?.into_raw())
});
