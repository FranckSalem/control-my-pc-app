package com.francksalem.controlmypc.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Surface
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat

val Go = Color(0xFF4CD98A)
val Warn = Color(0xFFF2B155)

private val Dark = darkColorScheme(
    primary = Go, onPrimary = Color(0xFF06210F), primaryContainer = Color(0xFF1D4631), onPrimaryContainer = Color(0xFFC9F5DB),
    secondary = Color(0xFF93A79B), onSecondary = Color(0xFF0F1713), secondaryContainer = Color(0xFF26352C), onSecondaryContainer = Color(0xFFE9F1EC),
    background = Color(0xFF0F1713), onBackground = Color(0xFFE9F1EC), surface = Color(0xFF0F1713), onSurface = Color(0xFFE9F1EC),
    surfaceVariant = Color(0xFF1C2922), onSurfaceVariant = Color(0xFFA3B6AB), outline = Color(0xFF4A5D52), outlineVariant = Color(0xFF26352C),
    surfaceContainerLowest = Color(0xFF0B110E), surfaceContainerLow = Color(0xFF141E19), surfaceContainer = Color(0xFF17221C),
    surfaceContainerHigh = Color(0xFF1C2922), surfaceContainerHighest = Color(0xFF233229),
    error = Color(0xFFFF9B8A), onError = Color(0xFF3B0A03), errorContainer = Color(0xFF5A1F16), onErrorContainer = Color(0xFFFFDAD3),
)
private val Light = lightColorScheme(
    primary = Color(0xFF0B7A48), onPrimary = Color.White, primaryContainer = Color(0xFFCDEFDB), onPrimaryContainer = Color(0xFF06331D),
    secondary = Color(0xFF53665B), onSecondary = Color.White, secondaryContainer = Color(0xFFDDE7E1), onSecondaryContainer = Color(0xFF14211A),
    background = Color(0xFFF4F7F5), onBackground = Color(0xFF14211A), surface = Color(0xFFF4F7F5), onSurface = Color(0xFF14211A),
    surfaceVariant = Color(0xFFE3EAE6), onSurfaceVariant = Color(0xFF53665B), outline = Color(0xFF8A9B91), outlineVariant = Color(0xFFD3DDD7),
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color(0xFFFDFEFD), surfaceContainer = Color.White,
    surfaceContainerHigh = Color(0xFFECF1EE), surfaceContainerHighest = Color(0xFFE3EAE6),
    error = Color(0xFFB3301C), onError = Color.White, errorContainer = Color(0xFFFFDAD3), onErrorContainer = Color(0xFF410900),
)

@Composable
fun Theme(mode: String, content: @Composable () -> Unit) {
    val dark = when (mode) { "sombre" -> true; "clair" -> false; else -> isSystemInDarkTheme() }
    val view = LocalView.current
    SideEffect {
        (view.context as? android.app.Activity)?.window?.let {
            WindowCompat.getInsetsController(it, view).run {
                isAppearanceLightStatusBars = !dark
                isAppearanceLightNavigationBars = !dark
            }
        }
    }
    val t = Typography()
    MaterialTheme(
        colorScheme = if (dark) Dark else Light,
        shapes = Shapes(small = RoundedCornerShape(10.dp), medium = RoundedCornerShape(16.dp), large = RoundedCornerShape(22.dp)),
        typography = t.copy(
            headlineMedium = TextStyle(fontSize = 28.sp, lineHeight = 34.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.5).sp),
            titleLarge = t.titleLarge.copy(fontWeight = FontWeight.SemiBold),
            titleMedium = t.titleMedium.copy(fontWeight = FontWeight.SemiBold),
        ),
    ) { Surface(color = MaterialTheme.colorScheme.background, content = content) }
}
