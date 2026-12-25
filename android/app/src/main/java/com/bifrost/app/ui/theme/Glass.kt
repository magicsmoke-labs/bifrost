package com.bifrost.app.ui.theme

import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Card
import androidx.compose.material3.CardColors
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.SwitchColors
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextFieldColors
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/** Continuity / HyperOS accent palette shared with the desktop dashboard. */
object Continuity {
    val Base = Color(0xFF0B0E14)
    val Blue = Color(0xFF0A84FF)
    val Teal = Color(0xFF40C8E0)
    val Green = Color(0xFF30D158)
    val Amber = Color(0xFFFFB340)
    val Red = Color(0xFFFF453A)
    val Violet = Color(0xFFBF5AF2)
    val Gray = Color(0xFF8E8E93)

    val TextPrimary = Color(0xFFF5F7FA)
    val TextSecondary = Color(0xFF9AA3B2)
    val TextTertiary = Color(0xFF656D7C)

    val GlassFill = Color(0x0DFFFFFF) // ~5% white
    val GlassFillStrong = Color(0x17FFFFFF) // ~9% white
    val Hairline = Color(0x14FFFFFF) // ~8% white
    val HairlineStrong = Color(0x24FFFFFF)
}

/** Full-screen obsidian backdrop with soft ambient light blooms. */
@Composable
fun BifrostBackdrop(
    modifier: Modifier = Modifier,
    content: @Composable BoxScope.() -> Unit,
) {
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(Continuity.Base)
            .drawBehind {
                drawRect(
                    Brush.radialGradient(
                        colors = listOf(Continuity.Blue.copy(alpha = 0.16f), Color.Transparent),
                        center = Offset(size.width * 0.05f, -size.height * 0.02f),
                        radius = size.width * 0.95f,
                    ),
                )
                drawRect(
                    Brush.radialGradient(
                        colors = listOf(Continuity.Violet.copy(alpha = 0.10f), Color.Transparent),
                        center = Offset(size.width * 1.05f, size.height * 0.12f),
                        radius = size.width * 0.8f,
                    ),
                )
                drawRect(
                    Brush.radialGradient(
                        colors = listOf(Continuity.Teal.copy(alpha = 0.07f), Color.Transparent),
                        center = Offset(size.width * 0.5f, size.height * 1.05f),
                        radius = size.width * 1.0f,
                    ),
                )
            },
        content = content,
    )
}

@Composable
fun glassCardColors(container: Color = Continuity.GlassFill): CardColors =
    CardDefaults.cardColors(
        containerColor = container,
        contentColor = Continuity.TextPrimary,
        disabledContainerColor = container.copy(alpha = container.alpha * 0.5f),
        disabledContentColor = Continuity.TextTertiary,
    )

/** Translucent frosted card with hairline border (drop-in for M3 Card). */
@Composable
fun GlassCard(
    modifier: Modifier = Modifier,
    shape: Shape = MaterialTheme.shapes.large,
    colors: CardColors = glassCardColors(),
    borderColor: Color = Continuity.Hairline,
    content: @Composable ColumnScope.() -> Unit,
) {
    Card(
        modifier = modifier,
        shape = shape,
        colors = colors,
        elevation = CardDefaults.cardElevation(defaultElevation = 0.dp),
        border = BorderStroke(1.dp, borderColor),
        content = content,
    )
}

/** Status dot with optional breathing halo (live connection indicator). */
@Composable
fun StatusDot(
    color: Color,
    modifier: Modifier = Modifier,
    pulsing: Boolean = false,
    size: Dp = 8.dp,
) {
    Box(modifier = modifier.size(size * 2.2f), contentAlignment = Alignment.Center) {
        if (pulsing) {
            val transition = rememberInfiniteTransition(label = "statusPulse")
            val scale by transition.animateFloat(
                initialValue = 1f,
                targetValue = 2.1f,
                animationSpec = infiniteRepeatable(
                    animation = tween(1600, easing = FastOutSlowInEasing),
                    repeatMode = RepeatMode.Restart,
                ),
                label = "pulseScale",
            )
            val alpha by transition.animateFloat(
                initialValue = 0.5f,
                targetValue = 0f,
                animationSpec = infiniteRepeatable(
                    animation = tween(1600, easing = FastOutSlowInEasing),
                    repeatMode = RepeatMode.Restart,
                ),
                label = "pulseAlpha",
            )
            Box(
                modifier = Modifier
                    .size(size)
                    .scale(scale)
                    .background(color.copy(alpha = alpha), CircleShape),
            )
        }
        Box(
            modifier = Modifier
                .size(size)
                .background(color, CircleShape),
        )
    }
}

/** Compact capsule chip (transport, RTT, permission state...). */
@Composable
fun GlassPill(
    text: String,
    modifier: Modifier = Modifier,
    tint: Color = Continuity.TextSecondary,
    icon: ImageVector? = null,
    filled: Boolean = true,
) {
    Row(
        modifier = modifier
            .background(
                if (filled) tint.copy(alpha = 0.14f) else Continuity.GlassFill,
                RoundedCornerShape(50),
            )
            .border(1.dp, tint.copy(alpha = 0.28f), RoundedCornerShape(50))
            .padding(horizontal = 9.dp, vertical = 3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(12.dp))
            Spacer(Modifier.width(4.dp))
        }
        Text(
            text = text,
            style = MaterialTheme.typography.labelSmall,
            fontWeight = FontWeight.SemiBold,
            color = tint,
            maxLines = 1,
        )
    }
}

/** Gradient app-icon style tile used for device glyphs and section icons. */
@Composable
fun IconTile(
    icon: ImageVector,
    tint: Color,
    modifier: Modifier = Modifier,
    size: Dp = 44.dp,
    contentDescription: String? = null,
) {
    Box(
        modifier = modifier
            .size(size)
            .background(
                Brush.verticalGradient(
                    listOf(Color.White.copy(alpha = 0.13f), Color.White.copy(alpha = 0.03f)),
                ),
                RoundedCornerShape(size * 0.3f),
            )
            .border(1.dp, Continuity.HairlineStrong, RoundedCornerShape(size * 0.3f)),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            tint = tint,
            modifier = Modifier.size(size * 0.5f),
        )
    }
}

/** iOS grouped-list style uppercase section header. */
@Composable
fun SectionHeader(text: String, modifier: Modifier = Modifier) {
    Text(
        text = text.uppercase(),
        style = SectionLabelStyle,
        color = Continuity.TextTertiary,
        modifier = modifier.padding(start = 6.dp, top = 6.dp),
    )
}

/** Shared Apple Continuity / HyperOS toggle switch colors. */
@Composable
fun continuitySwitchColors(checkedTrack: Color = Continuity.Green): SwitchColors =
    SwitchDefaults.colors(
        checkedThumbColor = Color.White,
        checkedTrackColor = checkedTrack,
        checkedBorderColor = Color.Transparent,
        uncheckedThumbColor = Color(0xFFD1D5DB),
        uncheckedTrackColor = Continuity.GlassFillStrong,
        uncheckedBorderColor = Continuity.HairlineStrong,
    )

/** Shared dark-glass text field colors matching the desktop input-field style. */
@Composable
fun continuityTextFieldColors(): TextFieldColors =
    OutlinedTextFieldDefaults.colors(
        focusedTextColor = Continuity.TextPrimary,
        unfocusedTextColor = Continuity.TextPrimary,
        cursorColor = Continuity.Blue,
        focusedContainerColor = Color.Black.copy(alpha = 0.30f),
        unfocusedContainerColor = Color.Black.copy(alpha = 0.22f),
        focusedBorderColor = Continuity.Blue.copy(alpha = 0.70f),
        unfocusedBorderColor = Continuity.Hairline,
        focusedLabelColor = Continuity.Blue,
        unfocusedLabelColor = Continuity.TextTertiary,
        focusedTrailingIconColor = Continuity.TextPrimary,
        unfocusedTrailingIconColor = Continuity.TextSecondary,
    )

