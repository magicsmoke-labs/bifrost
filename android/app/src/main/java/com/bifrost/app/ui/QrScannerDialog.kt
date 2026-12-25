package com.bifrost.app.ui

import android.Manifest
import android.content.pm.PackageManager
import android.util.Log
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.bifrost.app.protocol.QrPairingPayload
import com.bifrost.app.ui.theme.Continuity
import com.bifrost.app.ui.theme.IconTile
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * Full-screen Material 3 dialog using CameraX `PreviewView` + `ImageAnalysis` + pure-Java ZXing
 * `MultiFormatReader` (`PlanarYUVLuminanceSource`) to scan Bifrost desktop pairing QR codes.
 */
@Composable
fun QrScannerDialog(
    onDismiss: () -> Unit,
    onPayloadScanned: (QrPairingPayload) -> Unit,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current

    var hasCameraPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED
        )
    }
    var statusText by remember { mutableStateOf("Point camera at Bifrost Desktop QR code") }
    val handledOnce = remember { AtomicBoolean(false) }

    val permissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        hasCameraPermission = granted
        if (!granted) {
            statusText = "Camera permission is required to scan QR codes."
        }
    }

    LaunchedEffect(Unit) {
        if (!hasCameraPermission) {
            permissionLauncher.launch(Manifest.permission.CAMERA)
        }
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            shape = RoundedCornerShape(26.dp),
            color = Color(0xF5111622),
            border = BorderStroke(1.dp, Continuity.HairlineStrong),
            tonalElevation = 0.dp,
        ) {
            Column(
                modifier = Modifier.padding(18.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconTile(
                        icon = Icons.Filled.QrCodeScanner,
                        tint = Continuity.Blue,
                        size = 40.dp,
                    )
                    Spacer(Modifier.width(12.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Scan Desktop QR Code",
                            style = MaterialTheme.typography.titleMedium,
                            color = Continuity.TextPrimary,
                        )
                        Text(
                            text = statusText,
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                }

                if (hasCameraPermission) {
                    val executor = remember { Executors.newSingleThreadExecutor() }
                    val isDisposed = remember { AtomicBoolean(false) }
                    val cameraProviderRef = remember { AtomicReference<ProcessCameraProvider?>(null) }

                    DisposableEffect(lifecycleOwner) {
                        onDispose {
                            isDisposed.set(true)
                            val provider = cameraProviderRef.getAndSet(null)
                            if (provider != null) {
                                runCatching { provider.unbindAll() }
                            } else {
                                runCatching {
                                    val future = ProcessCameraProvider.getInstance(context)
                                    if (future.isDone) {
                                        future.get().unbindAll()
                                    }
                                }
                            }
                            executor.shutdownNow()
                        }
                    }

                    val viewfinderShape = RoundedCornerShape(18.dp)
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(320.dp)
                            .clip(viewfinderShape)
                            .border(1.dp, Continuity.HairlineStrong, viewfinderShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        AndroidView(
                            modifier = Modifier.fillMaxSize(),
                            factory = { ctx ->
                                val previewView = PreviewView(ctx)
                                val cameraProviderFuture = ProcessCameraProvider.getInstance(ctx)
                                cameraProviderFuture.addListener(
                                    {
                                        try {
                                            val provider = cameraProviderFuture.get()
                                            if (isDisposed.get()) {
                                                runCatching { provider.unbindAll() }
                                                return@addListener
                                            }
                                            cameraProviderRef.set(provider)
                                            val preview = Preview.Builder().build().also {
                                                it.surfaceProvider = previewView.surfaceProvider
                                            }

                                            val reader = MultiFormatReader().apply {
                                                setHints(
                                                    mapOf(
                                                        DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
                                                        DecodeHintType.TRY_HARDER to true,
                                                    )
                                                )
                                            }

                                            val analysis = ImageAnalysis.Builder()
                                                .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                                                .build()

                                            analysis.setAnalyzer(executor) { imageProxy ->
                                                try {
                                                    if (handledOnce.get() || isDisposed.get()) return@setAnalyzer
                                                    val plane = imageProxy.planes[0]
                                                    val buffer = plane.buffer
                                                    val bytes = ByteArray(buffer.remaining())
                                                    buffer.get(bytes)

                                                    val width = imageProxy.width
                                                    val height = imageProxy.height
                                                    val rowStride = plane.rowStride

                                                    val source = PlanarYUVLuminanceSource(
                                                        bytes,
                                                        rowStride,
                                                        height,
                                                        0,
                                                        0,
                                                        width,
                                                        height,
                                                        false,
                                                    )
                                                    val bitmap = BinaryBitmap(HybridBinarizer(source))
                                                    val result = runCatching { reader.decodeWithState(bitmap) }
                                                        .getOrNull()
                                                    reader.reset()

                                                    val rawText = result?.text
                                                    if (!rawText.isNullOrBlank()) {
                                                        val parsed = runCatching {
                                                            QrPairingPayload.decodeStr(rawText)
                                                        }.getOrNull()
                                                        if (parsed != null && handledOnce.compareAndSet(false, true)) {
                                                            ContextCompat.getMainExecutor(ctx).execute {
                                                                runCatching { cameraProviderRef.getAndSet(null)?.unbindAll() }
                                                                onPayloadScanned(parsed)
                                                            }
                                                        } else if (parsed == null) {
                                                            ContextCompat.getMainExecutor(ctx).execute {
                                                                statusText = "QR detected, but not a valid Bifrost pairing code."
                                                            }
                                                        }
                                                    }
                                                } catch (t: Throwable) {
                                                    Log.d("QrScannerDialog", "Frame decode skipped: ${t.message}")
                                                } finally {
                                                    imageProxy.close()
                                                }
                                            }

                                            provider.unbindAll()
                                            provider.bindToLifecycle(
                                                lifecycleOwner,
                                                CameraSelector.DEFAULT_BACK_CAMERA,
                                                preview,
                                                analysis,
                                            )
                                        } catch (t: Throwable) {
                                            statusText = "Camera unavailable: ${t.message}"
                                        }
                                    },
                                    ContextCompat.getMainExecutor(ctx),
                                )
                                previewView
                            },
                        )

                        // Subtle Continuity reticle + animated scan beam
                        QrViewfinderOverlay(modifier = Modifier.fillMaxSize())
                    }
                } else {
                    Button(
                        onClick = { permissionLauncher.launch(Manifest.permission.CAMERA) },
                        modifier = Modifier.fillMaxWidth().height(46.dp),
                        shape = RoundedCornerShape(50),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = Continuity.Blue,
                            contentColor = Color.White,
                        ),
                    ) {
                        Text("Grant Camera Permission")
                    }
                }

                OutlinedButton(
                    onClick = onDismiss,
                    modifier = Modifier.fillMaxWidth().height(44.dp),
                    shape = RoundedCornerShape(50),
                    border = BorderStroke(1.dp, Continuity.HairlineStrong),
                ) {
                    Text("Cancel", color = Continuity.TextPrimary)
                }
            }
        }
    }
}

@Composable
private fun QrViewfinderOverlay(modifier: Modifier = Modifier) {
    val transition = rememberInfiniteTransition(label = "qrScan")
    val scanY by transition.animateFloat(
        initialValue = 0.16f,
        targetValue = 0.84f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 2200, easing = LinearEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "scanLineY",
    )

    Canvas(modifier = modifier) {
        val frameSize = minOf(size.width, size.height) * 0.68f
        val left = (size.width - frameSize) / 2f
        val top = (size.height - frameSize) / 2f
        val right = left + frameSize
        val bottom = top + frameSize
        val cornerLen = frameSize * 0.14f
        val stroke = 3.dp.toPx()
        val bracketColor = Continuity.Blue

        // Top-left
        drawLine(bracketColor, Offset(left, top + cornerLen), Offset(left, top), stroke, StrokeCap.Round)
        drawLine(bracketColor, Offset(left, top), Offset(left + cornerLen, top), stroke, StrokeCap.Round)
        // Top-right
        drawLine(bracketColor, Offset(right - cornerLen, top), Offset(right, top), stroke, StrokeCap.Round)
        drawLine(bracketColor, Offset(right, top), Offset(right, top + cornerLen), stroke, StrokeCap.Round)
        // Bottom-left
        drawLine(bracketColor, Offset(left, bottom - cornerLen), Offset(left, bottom), stroke, StrokeCap.Round)
        drawLine(bracketColor, Offset(left, bottom), Offset(left + cornerLen, bottom), stroke, StrokeCap.Round)
        // Bottom-right
        drawLine(bracketColor, Offset(right - cornerLen, bottom), Offset(right, bottom), stroke, StrokeCap.Round)
        drawLine(bracketColor, Offset(right, bottom), Offset(right, bottom - cornerLen), stroke, StrokeCap.Round)

        // Subtle sweeping scan beam
        val beamY = top + frameSize * scanY
        drawLine(
            brush = Brush.horizontalGradient(
                colors = listOf(Color.Transparent, Continuity.Teal.copy(alpha = 0.75f), Color.Transparent),
                startX = left + stroke * 2,
                endX = right - stroke * 2,
            ),
            start = Offset(left + stroke * 2, beamY),
            end = Offset(right - stroke * 2, beamY),
            strokeWidth = 2.dp.toPx(),
            cap = StrokeCap.Round,
        )
    }
}
