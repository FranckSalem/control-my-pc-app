//! Décodage des commandes souris / clavier envoyées par le téléphone.

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// Position absolue sur un écran, de 0 à 65535.
    Move { monitor: u8, x: u16, y: u16 },
    /// 0 = gauche, 1 = droit, 2 = milieu.
    Button { button: u8, down: bool },
    /// Unités Windows : 120 = un cran.
    Wheel { dx: i16, dy: i16 },
    Key { vk: u16, down: bool },
    Text(String),
}

pub fn parse(b: &[u8]) -> Option<Input> {
    let u = |i: usize| Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]));
    Some(match b.first()? {
        1 => Input::Move { monitor: *b.get(1)?, x: u(2)?, y: u(4)? },
        3 => Input::Button { button: (*b.get(1)?).min(2), down: *b.get(2)? != 0 },
        4 => Input::Wheel { dx: u(1)? as i16, dy: u(3)? as i16 },
        5 => Input::Key { vk: u(1)?, down: *b.get(3)? != 0 },
        6 => Input::Text(String::from_utf8(b[1..].to_vec()).ok()?),
        _ => return None,
    })
}

/// Retient ce qui est enfoncé pour tout relâcher si la connexion tombe.
#[derive(Default)]
pub struct Held {
    keys: Vec<u16>,
    buttons: Vec<u8>,
}

impl Held {
    pub fn track(&mut self, i: &Input) {
        match *i {
            Input::Key { vk, down } => {
                self.keys.retain(|k| *k != vk);
                if down {
                    self.keys.push(vk);
                }
            }
            Input::Button { button, down } => {
                self.buttons.retain(|k| *k != button);
                if down {
                    self.buttons.push(button);
                }
            }
            _ => {}
        }
    }
    pub fn release(&mut self) -> Vec<Input> {
        let b = self.buttons.drain(..).map(|button| Input::Button { button, down: false });
        b.chain(self.keys.drain(..).rev().map(|vk| Input::Key { vk, down: false })).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode() {
        assert_eq!(parse(&[1, 0, 0x80, 0, 0xff, 0xff]), Some(Input::Move { monitor: 0, x: 32768, y: 65535 }));
        assert_eq!(parse(&[4, 0, 0, 0xff, 0x88]), Some(Input::Wheel { dx: 0, dy: -120 }));
        assert_eq!(parse("\u{6}é😀".as_bytes()), Some(Input::Text("é😀".into())));
        assert_eq!(parse(&[1, 0]), None);
        assert_eq!(parse(&[]), None);
    }
    #[test]
    fn releases_everything() {
        let mut h = Held::default();
        h.track(&Input::Key { vk: 17, down: true });
        h.track(&Input::Button { button: 0, down: true });
        h.track(&Input::Key { vk: 65, down: true });
        h.track(&Input::Key { vk: 65, down: false });
        assert_eq!(h.release().len(), 2);
        assert!(h.release().is_empty());
    }
}
