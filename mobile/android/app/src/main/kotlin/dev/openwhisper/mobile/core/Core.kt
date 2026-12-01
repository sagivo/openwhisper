package dev.openwhisper.mobile.core

import android.content.Context
import dev.openwhisper.mobile.models.ModelDownloader
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import uniffi.openwhisper_mobile.Config
import uniffi.openwhisper_mobile.DictationPipeline
import uniffi.openwhisper_mobile.ProgressListener
import uniffi.openwhisper_mobile.TranscriptionResult
import uniffi.openwhisper_mobile.defaultConfig
import uniffi.openwhisper_mobile.autoPopulateModelPaths
import uniffi.openwhisper_mobile.pcmI16ToF32
import java.io.File

/**
 * Singleton bridge to the shared Rust core. Config lives in SharedPreferences
 * (JSON), models live in filesDir/models, inference runs on Dispatchers.Default.
 */
object Core {
    const val PREFS = "openwhisper"

    @Volatile
    lateinit var pipeline: DictationPipeline
        private set

    fun init(context: Context) {
        if (this::pipeline.isInitialized) return
        pipeline = DictationPipeline(loadConfig(context))
    }

    fun modelsDir(context: Context): File =
        File(context.filesDir, "models").apply { mkdirs() }

    fun loadConfig(context: Context): Config {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val json = prefs.getString("config", null)
        val base = if (json != null) configFromJson(JSONObject(json)) else defaultConfig()
        return autoPopulateModelPaths(base, modelsDir(context).absolutePath)
    }

    fun saveConfig(context: Context, config: Config) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putString("config", configToJson(config).toString())
            .apply()
        pipeline.updateConfig(config)
    }

    /** Run a finished recording through the pipeline off the main thread. */
    suspend fun dictate(
        pcm: ShortArray,
        listener: ProgressListener? = null,
    ): TranscriptionResult = withContext(Dispatchers.Default) {
        pipeline.transcribe(pcmI16ToF32(pcm.toList()), listener)
    }

    /** Download a catalog model into the models dir. */
    suspend fun downloadModel(
        context: Context,
        id: String,
        onProgress: (downloaded: Long, total: Long) -> Unit,
    ): File {
        val info = uniffi.openwhisper_mobile.listModels().first { it.id == id }
        val target = File(modelsDir(context), info.fileName)
        withContext(Dispatchers.IO) {
            ModelDownloader.download(
                info.url,
                target,
                minimumBytes = (info.sizeBytes.toLong() * 95L) / 100L,
                onProgress = onProgress,
            )
        }
        syncModelPaths(context)
        return target
    }

    /** Push paths for newly downloaded models into both persisted config and the live pipeline. */
    fun syncModelPaths(context: Context) {
        saveConfig(context, loadConfig(context))
    }

    fun isModelDownloaded(context: Context, fileName: String): Boolean {
        val file = File(modelsDir(context), fileName)
        val expected = uniffi.openwhisper_mobile.listModels()
            .firstOrNull { it.fileName == fileName }
            ?.sizeBytes
            ?.toLong()
            ?: 1L
        return file.isFile && file.length() >= (expected * 95L) / 100L
    }

    fun configToJson(c: Config): JSONObject = JSONObject().apply {
        put("whisper_model_path", c.whisperModelPath)
        put("llm_model_path", c.llmModelPath)
        put("refine_prompt", c.refinePrompt)
        put("use_llm_refinement", c.useLlmRefinement)
        put("language", c.language)
        put("fast_paste", c.fastPaste)
        put("max_recording_seconds", c.maxRecordingSeconds.toInt())
        put("inference_threads", c.inferenceThreads.toInt())
    }

    fun configFromJson(o: JSONObject): Config = Config(
        whisperModelPath = o.optString("whisper_model_path", ""),
        llmModelPath = o.optString("llm_model_path", ""),
        refinePrompt = o.optString("refine_prompt", defaultConfig().refinePrompt),
        useLlmRefinement = o.optBoolean("use_llm_refinement", true),
        language = o.optString("language", "auto"),
        fastPaste = o.optBoolean("fast_paste", true),
        maxRecordingSeconds = o.optInt("max_recording_seconds", 60).toUInt(),
        inferenceThreads = o.optInt("inference_threads", 0).toUInt(),
    )
}
