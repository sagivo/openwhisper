package dev.openwhisper.mobile.audio

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Captures 16 kHz mono PCM-16 from AudioRecord — the exact format the Rust
 * core expects, so no resampling on the phone. Call [start] once, [stop]
 * to collect the buffer. Recording auto-stops after [maxSeconds].
 */
class PcmRecorder(private val maxSeconds: Int = 60) {

    private val mutex = Mutex()
    private var recorder: AudioRecord? = null
    private var job: Job? = null
    private val chunks = ArrayList<ShortArray>()
    private var totalSamples = 0L

    val isRecording: Boolean get() = job?.isActive == true

    @SuppressLint("MissingPermission") // callers verify RECORD_AUDIO first
    fun start(
        scope: CoroutineScope,
        onError: (Throwable) -> Unit = {},
        onLimitReached: () -> Unit = {},
    ): Boolean {
        if (isRecording) return false
        chunks.clear()
        totalSamples = 0

        val minBuf = AudioRecord.getMinBufferSize(SAMPLE_RATE, CHANNELS, FORMAT)
        if (minBuf <= 0) {
            onError(IllegalStateException("The microphone is unavailable on this device"))
            return false
        }
        val rec = try {
            AudioRecord(
                MediaRecorder.AudioSource.MIC,
                SAMPLE_RATE,
                CHANNELS,
                FORMAT,
                maxOf(minBuf, 8192),
            )
        } catch (e: Throwable) {
            onError(e)
            return false
        }
        recorder = rec

        job = scope.launch(Dispatchers.IO) {
            if (rec.state != AudioRecord.STATE_INITIALIZED) {
                onError(IllegalStateException("AudioRecord failed to initialize"))
                rec.release()
                recorder = null
                return@launch
            }
            try {
                rec.startRecording()
                val chunk = ShortArray(2048)
                while (isActive && totalSamples < SAMPLE_RATE.toLong() * maxSeconds) {
                    val read = rec.read(chunk, 0, chunk.size)
                    if (read > 0) {
                        mutex.withLock {
                            chunks.add(chunk.copyOf(read))
                            totalSamples += read
                        }
                    } else if (read < 0) {
                        onError(IllegalStateException("AudioRecord read error: $read"))
                        break
                    }
                }
                if (isActive && totalSamples >= SAMPLE_RATE.toLong() * maxSeconds) {
                    onLimitReached()
                }
            } catch (e: Throwable) {
                if (isActive) onError(e)
            } finally {
                runCatching { rec.stop() }
                rec.release()
                recorder = null
            }
        }
        return true
    }

    /** Stop recording and return everything captured so far. */
    suspend fun stop(): ShortArray {
        job?.cancel()
        job?.join()
        recorder = null
        return mutex.withLock {
            val out = ShortArray(totalSamples.toInt())
            var i = 0
            for (c in chunks) {
                System.arraycopy(c, 0, out, i, c.size)
                i += c.size
            }
            chunks.clear()
            out
        }
    }

    companion object {
        const val SAMPLE_RATE = 16_000
        const val CHANNELS = AudioFormat.CHANNEL_IN_MONO
        const val FORMAT = AudioFormat.ENCODING_PCM_16BIT
    }
}
