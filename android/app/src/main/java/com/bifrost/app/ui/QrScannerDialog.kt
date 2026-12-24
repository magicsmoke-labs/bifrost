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
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.bifrost.app.protocol.QrPairingPayload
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
            shape = MaterialTheme.shapes.large,
            tonalElevation = 6.dp,
        ) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = "Scan Desktop QR Code",
                    style = MaterialTheme.typography.titleLarge,
                )
                Text(
                    text = statusText,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )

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

                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(320.dp),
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
                    }
                } else {
                    Button(
                        onClick = { permissionLauncher.launch(Manifest.permission.CAMERA) },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Grant Camera Permission")
                    }
                }

                Spacer(modifier = Modifier.height(4.dp))
                OutlinedButton(
                    onClick = onDismiss,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text("Cancel")
                }
            }
        }
    }
}
