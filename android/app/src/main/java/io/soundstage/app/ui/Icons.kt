package io.soundstage.app.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp

private fun icon(path: String): ImageVector =
    ImageVector.Builder(defaultWidth = 24.dp, defaultHeight = 24.dp, viewportWidth = 24f, viewportHeight = 24f)
        .addPath(
            pathData = addPathNodes(path),
            stroke = SolidColor(Color.White),
            strokeLineWidth = 1.7f,
            strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round,
        )
        .build()

private fun circle(x: Float, y: Float, r: Float) = "M${x - r} ${y}a$r $r 0 1 0 ${2 * r} 0a$r $r 0 1 0 ${-2 * r} 0"

private fun box(x: Float, y: Float, w: Float, h: Float, r: Float) =
    "M${x + r} ${y}H${x + w - r}a$r $r 0 0 1 $r ${r}V${y + h - r}a$r $r 0 0 1 ${-r} ${r}H${x + r}" +
        "a$r $r 0 0 1 ${-r} ${-r}V${y + r}a$r $r 0 0 1 $r ${-r}z"

object Icons {
    val Listen = icon("M4 13a8 8 0 0 1 16 0" + box(3f, 13f, 4.5f, 7f, 2f) + box(16.5f, 13f, 4.5f, 7f, 2f))
    val Sound = icon("M5 4v9M5 17v3M12 4v3M12 11v9M19 4v11M19 19v1" + circle(5f, 15f, 2f) + circle(12f, 9f, 2f) + circle(19f, 17f, 2f))
    val Phones = icon("M5 14v-2a7 7 0 0 1 14 0v2M5 13h2.5v7H6a2 2 0 0 1 -2 -2v-3a2 2 0 0 1 1 -2zM19 13h-2.5v7H18a2 2 0 0 0 2 -2v-3a2 2 0 0 0 -1 -2z")
    val More = icon(
        box(4f, 4f, 6.5f, 6.5f, 1.5f) + box(13.5f, 4f, 6.5f, 6.5f, 1.5f) +
            box(4f, 13.5f, 6.5f, 6.5f, 1.5f) + box(13.5f, 13.5f, 6.5f, 6.5f, 1.5f),
    )
    val Back = icon("M15 5l-7 7 7 7")
    val Go = icon("M9 5l7 7 -7 7")
    val Power = icon("M12 4v8M7 7a7 7 0 1 0 10 0")
    val Cube = icon("M12 3l8 4.5v9L12 21l-8 -4.5v-9zM4 7.5l8 4.5 8 -4.5M12 12v9")
    val Head = icon(circle(12f, 12f, 6.5f) + "M12 2.5v3M5.5 12H3M21 12h-2.5M10 11h.01M14 11h.01")
    val Mixer = icon("M6 20V10M12 20V4M18 20v-7")
    val Room = icon("M3 11l9 -7 9 7M5 10v10h14V10M9 16a3 3 0 0 1 6 0")
    val Ear = icon("M7 10a5 5 0 0 1 10 0c0 4 -4 4 -4 8a2.5 2.5 0 0 1 -4.5 1.5M10 10a2 2 0 0 1 4 0c0 2 -2 2 -2 4")
    val Target = icon(circle(12f, 12f, 8f) + circle(12f, 12f, 3f) + "M12 2v3M12 19v3M2 12h3M19 12h3")
    val Pulse = icon("M3 12h4l2.5 -7 4 14 2.5 -7h5")
    val Profile = icon("M5 6h14M5 12h14M5 18h8")
    val Gear = icon(
        circle(12f, 12f, 3f) + "M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1",
    )
    val Play = icon("M7 5l12 7 -12 7z")
    val Stop = icon(box(6f, 6f, 12f, 12f, 1.5f))
    val Check = icon("M5 12.5l4.5 4.5L19 7.5")
    val Close = icon("M6 6l12 12M18 6L6 18")
    val Plus = icon("M12 5v14M5 12h14")
    val Device = icon(box(7f, 3f, 10f, 18f, 2.5f) + "M11 18h2")
    val Warning = icon("M12 4l9 16H3zM12 10v4M12 17h.01")
}
