package dev.openwhisper.mobile.ime

import android.inputmethodservice.InputMethodService
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.Toast
import dev.openwhisper.mobile.audio.PcmRecorder
import dev.openwhisper.mobile.core.Core
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.openwhisper_mobile.PipelineEvent
import uniffi.openwhisper_mobile.ProgressListener

/**
 * The dictation keyboard. Deliberately minimal — a mic, space, backspace,
 * enter, and a switch-to-next-input button. Dictated text is committed
 * directly into the focused field, so there is no paste/injection problem
 * (the desktop app's Accessibility-adjacent problem does not exist here).
 *
 * Fast-paste mirrors desktop semantics: raw transcript goes in immediately,
 * then is replaced by the refined text when the refiner finishes.
 */
class WhisperImeService : InputMethodService() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val mainHandler = android.os.Handler(android.os.Looper.getMainLooper())
    private lateinit var recorder: PcmRecorder
    private var micButton: Button? = null
    private var recording = false

    override fun onCreate() {
        super.onCreate()
        Core.init(this)
        recorder = PcmRecorder(Core.loadConfig(this).maxRecordingSeconds.toInt().coerceAtLeast(5))
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    override fun onEvaluateFullscreenMode(): Boolean = false

    override fun onCreateInputView(): View {
        val ctx = this
        val density = resources.displayMetrics.density
        fun dp(v: Int) = (v * density).toInt()

        val root = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(0xFFF3F3F3.toInt())
        }

        // Row 1: utilities
        val row1 = LinearLayout(ctx).apply { orientation = LinearLayout.HORIZONTAL }
        fun utilButton(label: String, weight: Float, onClick: () -> Unit): Button =
            Button(ctx).apply {
                text = label
                isAllCaps = false
                layoutParams = LinearLayout.LayoutParams(0, dp(52), weight).apply {
                    setMargins(dp(4), dp(6), dp(4), dp(2))
                }
                setOnClickListener { onClick() }
            }

        row1.addView(utilButton("🌐", 1f) { switchToNextInputMethod(false) })

        row1.addView(utilButton("space", 4f) {
            currentInputConnection?.commitText(" ", 1)
        })

        row1.addView(utilButton("⌫", 1f) {
            val ic = currentInputConnection ?: return@utilButton
            val before = ic.getTextBeforeCursor(1, 0)
            if (!before.isNullOrEmpty()) ic.deleteSurroundingText(1, 0)
        })

        row1.addView(utilButton("↵", 1f) {
            currentInputConnection?.commitText("\n", 1)
        })

        // Row 2: the mic
        micButton = Button(ctx).apply {
            text = "🎙  Tap to dictate"
            isAllCaps = false
            textSize = 16f
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, dp(56),
            ).apply { setMargins(dp(4), dp(2), dp(4), dp(6)) }
            setOnClickListener { toggleRecording() }
        }

        root.addView(row1)
        root.addView(micButton)
        return root
    }

    private fun toggleRecording() {
        val button = micButton ?: return
        if (!recording) {
            if (!hasMicPermission()) {
                Toast.makeText(
                    this,
                    "Open OpenWhisper and grant microphone access first",
                    Toast.LENGTH_LONG,
                ).show()
                return
            }
            recording = true
            button.text = "●  Listening… tap to stop"
            val started = recorder.start(
                scope,
                onError = { error ->
                    mainHandler.post {
                        recording = false
                        Toast.makeText(this, "Microphone unavailable: ${error.localizedMessage}", Toast.LENGTH_LONG).show()
                        setMicIdle(button)
                    }
                },
                onLimitReached = {
                    mainHandler.post {
                        if (recording) button.text = "Maximum reached — tap stop"
                    }
                },
            )
            if (!started) {
                recording = false
                setMicIdle(button)
            }
        } else {
            recording = false
            button.text = "Transcribing…"
            scope.launch {
                val pcm = try {
                    recorder.stop()
                } catch (e: Exception) {
                    setMicIdle(button)
                    return@launch
                }
                val cfg = Core.loadConfig(this@WhisperImeService)
                val listener = object : ProgressListener {
                    override fun onEvent(event: PipelineEvent) {
                        if (event == PipelineEvent.REFINING) {
                            setMicText(button, "✨ Refining…")
                        }
                    }
                }
                try {
                    val result = Core.dictate(pcm, listener)
                    withContext(Dispatchers.Main) {
                        insertResult(result, cfg.fastPaste)
                        setMicIdle(button)
                    }
                } catch (e: Exception) {
                    withContext(Dispatchers.Main) {
                        Toast.makeText(this@WhisperImeService, "Dictation failed: ${e.message}", Toast.LENGTH_LONG).show()
                        setMicIdle(button)
                    }
                }
            }
        }
    }

    private fun insertResult(result: uniffi.openwhisper_mobile.TranscriptionResult, fastPaste: Boolean) {
        val ic = currentInputConnection ?: return
        if (result.raw.isBlank()) {
            Toast.makeText(this, "Heard only silence", Toast.LENGTH_SHORT).show()
            return
        }
        ic.beginBatchEdit()
        ic.commitText(result.raw, 1)
        if (fastPaste && result.refined.isNotBlank()) {
            // Replace the raw text we just committed with the refined text.
            ic.deleteSurroundingText(result.raw.length, 0)
            ic.commitText(result.refined, 1)
        }
        ic.endBatchEdit()
    }

    private fun setMicIdle(button: Button) {
        setMicText(button, "🎙  Tap to dictate")
    }

    private fun setMicText(button: Button, text: String) {
        // Touch UI only from the main thread.
        mainHandler.post { button.text = text }
    }

    private fun hasMicPermission(): Boolean =
        checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) ==
            android.content.pm.PackageManager.PERMISSION_GRANTED
}
