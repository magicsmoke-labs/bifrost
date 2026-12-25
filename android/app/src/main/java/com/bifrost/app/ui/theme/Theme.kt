package com.bifrost.app.ui.theme

import android.app.Activity
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat

/**
 * Bifrost "Continuity Glass" theme — Apple Continuity / Xiaomi HyperOS
 * interconnect aesthetic: deep obsidian base, translucent glass surfaces,
 * hairline borders, crisp tight typography.
 *
 * The app is intentionally dark-first so the glass surfaces read correctly
 * and match the desktop dashboard.
 */
private val BifrostDarkColors = darkColorScheme(
    primary = Continuity.Blue,
    onPrimary = Color.White,
    primaryContainer = Color(0xFF0A3A6B),
    onPrimaryContainer = Color(0xFFD6E8FF),
    secondary = Continuity.Teal,
    onSecondary = Color(0xFF00262E),
    secondaryContainer = Color(0x2640C8E0),
    onSecondaryContainer = Color(0xFFCFF4FB),
    tertiary = Continuity.Green,
    onTertiary = Color(0xFF00290F),
    tertiaryContainer = Color(0x2630D158),
    onTertiaryContainer = Color(0xFFB9F5C8),
    background = Continuity.Base,
    onBackground = Continuity.TextPrimary,
    surface = Continuity.Base,
    onSurface = Continuity.TextPrimary,
    surfaceVariant = Color(0xFF1A202E),
    onSurfaceVariant = Continuity.TextSecondary,
    surfaceTint = Color.Transparent,
    surfaceContainerLowest = Color(0xFF080A0F),
    surfaceContainerLow = Color(0xFF10141C),
    surfaceContainer = Color(0xFF131823),
    surfaceContainerHigh = Color(0xFF1A202E),
    surfaceContainerHighest = Color(0xFF222A3B),
    inverseSurface = Color(0xFFE8ECF2),
    inverseOnSurface = Color(0xFF131823),
    outline = Color(0x33FFFFFF),
    outlineVariant = Color(0x14FFFFFF),
    error = Continuity.Red,
    onError = Color.White,
    errorContainer = Color(0x33FF453A),
    onErrorContainer = Color(0xFFFFDAD6),
    scrim = Color(0xCC000000),
)

private val SystemSans = FontFamily.SansSerif

private val BifrostTypography = Typography().run {
    copy(
        headlineMedium = headlineMedium.copy(
            fontFamily = SystemSans,
            fontWeight = FontWeight.SemiBold,
            fontSize = 28.sp,
            letterSpacing = (-0.6).sp,
        ),
        headlineSmall = headlineSmall.copy(
            fontFamily = SystemSans,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = (-0.4).sp,
        ),
        titleLarge = titleLarge.copy(
            fontFamily = SystemSans,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = (-0.3).sp,
        ),
        titleMedium = titleMedium.copy(
            fontFamily = SystemSans,
            fontWeight = FontWeight.SemiBold,
            fontSize = 16.sp,
            letterSpacing = (-0.15).sp,
        ),
        titleSmall = titleSmall.copy(
            fontFamily = SystemSans,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = (-0.05).sp,
        ),
        bodyLarge = bodyLarge.copy(fontFamily = SystemSans, letterSpacing = 0.sp),
        bodyMedium = bodyMedium.copy(fontFamily = SystemSans, letterSpacing = 0.sp),
        bodySmall = bodySmall.copy(
            fontFamily = SystemSans,
            letterSpacing = 0.05.sp,
            lineHeight = 17.sp,
        ),
        labelLarge = labelLarge.copy(
            fontFamily = SystemSans,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 0.sp,
        ),
        labelMedium = labelMedium.copy(fontFamily = SystemSans, fontWeight = FontWeight.Medium),
        labelSmall = labelSmall.copy(fontFamily = SystemSans, letterSpacing = 0.3.sp),
    )
}

/** Small uppercase section header style (iOS grouped-list style). */
val SectionLabelStyle = TextStyle(
    fontFamily = SystemSans,
    fontWeight = FontWeight.SemiBold,
    fontSize = 11.sp,
    letterSpacing = 1.1.sp,
)

private val BifrostShapes = Shapes(
    extraSmall = RoundedCornerShape(8.dp),
    small = RoundedCornerShape(12.dp),
    medium = RoundedCornerShape(16.dp),
    large = RoundedCornerShape(22.dp),
    extraLarge = RoundedCornerShape(28.dp),
)

@Composable
fun BifrostTheme(
    @Suppress("UNUSED_PARAMETER") darkTheme: Boolean = isSystemInDarkTheme(),
    @Suppress("UNUSED_PARAMETER") dynamicColor: Boolean = false,
    content: @Composable () -> Unit,
) {
    val view = LocalView.current
    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as? Activity)?.window ?: return@SideEffect
            // Dark glass UI → always light system-bar icons.
            WindowCompat.getInsetsController(window, view).apply {
                isAppearanceLightStatusBars = false
                isAppearanceLightNavigationBars = false
            }
        }
    }

    MaterialTheme(
        colorScheme = BifrostDarkColors,
        typography = BifrostTypography,
        shapes = BifrostShapes,
        content = content,
    )
}
