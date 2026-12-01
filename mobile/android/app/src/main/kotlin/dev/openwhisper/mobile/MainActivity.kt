package dev.openwhisper.mobile

import android.Manifest
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.view.inputmethod.InputMethodManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsControllerCompat
import dev.openwhisper.mobile.audio.PcmRecorder
import dev.openwhisper.mobile.core.Core
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.openwhisper_mobile.ModelInfo
import uniffi.openwhisper_mobile.PipelineEvent
import uniffi.openwhisper_mobile.listModels
import kotlin.math.sin

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.statusBarColor = android.graphics.Color.rgb(247, 248, 252)
        WindowCompat.setDecorFitsSystemWindows(window, true)
        WindowInsetsControllerCompat(window, window.decorView).isAppearanceLightStatusBars = true
        setContent { OpenWhisperApp() }
    }
}

@Composable
private fun OpenWhisperApp() {
    val context = LocalContext.current
    var tutorialComplete by remember {
        mutableStateOf(context.getSharedPreferences(Core.PREFS, 0).getBoolean("tutorial_complete", false))
    }
    MaterialTheme(colorScheme = androidx.compose.material3.lightColorScheme()) {
        if (tutorialComplete) {
            MainScreen()
        } else {
            OnboardingScreen {
                context.getSharedPreferences(Core.PREFS, 0).edit().putBoolean("tutorial_complete", true).apply()
                tutorialComplete = true
            }
        }
    }
}

private enum class MainTab(val label: String, val icon: String) {
    Dictate("Dictate", "🎙"), Models("Models", "↓"), Settings("Settings", "⚙")
}

@Composable
@OptIn(ExperimentalMaterial3Api::class)
private fun MainScreen() {
    var tab by remember { mutableStateOf(MainTab.Dictate) }
    Scaffold(
        topBar = { TopAppBar(title = { Text("🤫 OpenWhisper") }) },
        bottomBar = {
            NavigationBar {
                MainTab.values().forEach { item ->
                    NavigationBarItem(
                        selected = tab == item,
                        onClick = { tab = item },
                        icon = { Text(item.icon) },
                        label = { Text(item.label) },
                    )
                }
            }
        },
    ) { padding ->
        when (tab) {
            MainTab.Dictate -> DictateScreen(Modifier.padding(padding))
            MainTab.Models -> ModelsScreen(Modifier.padding(padding))
            MainTab.Settings -> SettingsScreen(Modifier.padding(padding))
        }
    }
}

@Composable
private fun OnboardingScreen(onComplete: () -> Unit) {
    val context = LocalContext.current
    val defaults = remember { listModels().filter { it.isDefault } }
    val scope = rememberCoroutineScope()
    var hasMic by remember { mutableStateOf(hasMicrophone(context)) }
    var micDenied by remember { mutableStateOf(false) }
    val micLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        hasMic = granted
        micDenied = !granted
    }
    var retry by remember { mutableIntStateOf(0) }
    var phase by remember { mutableIntStateOf(0) }
    var downloadProgress by remember { mutableStateOf<Map<String, Float>>(emptyMap()) }
    var downloadError by remember { mutableStateOf<String?>(null) }
    var keyboardEnabled by remember { mutableStateOf(isKeyboardEnabled(context)) }
    var result by remember { mutableStateOf<uniffi.openwhisper_mobile.TranscriptionResult?>(null) }
    var testing by remember { mutableStateOf(false) }
    var testStatus by remember { mutableStateOf("Say “I’m ready to use OpenWhisper”, then tap stop.") }
    var recording by remember { mutableStateOf(false) }
    val recorder = remember { PcmRecorder(60) }

    LaunchedEffect(retry) {
        phase = 0
        downloadError = null
        for (model in defaults) {
            if (Core.isModelDownloaded(context, model.fileName)) {
                downloadProgress = downloadProgress + (model.id to 1f)
                continue
            }
            downloadProgress = downloadProgress + (model.id to 0f)
            try {
                Core.downloadModel(context, model.id) { done, total ->
                    if (total > 0) {
                        scope.launch { downloadProgress = downloadProgress + (model.id to done.toFloat() / total.toFloat()) }
                    }
                }
                downloadProgress = downloadProgress + (model.id to 1f)
            } catch (e: Exception) {
                downloadError = e.localizedMessage ?: "Model download failed"
                break
            }
        }
        if (downloadError == null && defaults.all { Core.isModelDownloaded(context, it.fileName) }) {
            Core.syncModelPaths(context)
            phase = 1
        }
    }

    LaunchedEffect(phase) {
        if (phase == 1) {
            while (true) {
                hasMic = hasMicrophone(context)
                keyboardEnabled = isKeyboardEnabled(context)
                delay(500)
            }
        }
    }

    val totalBytes = defaults.sumOf { it.sizeBytes.toLong() }.coerceAtLeast(1L)
    val completedBytes = defaults.sumOf { model ->
        (model.sizeBytes.toLong() * (downloadProgress[model.id] ?: 0f)).toLong()
    }
    val overall = (completedBytes.toFloat() / totalBytes.toFloat()).coerceIn(0f, 1f)

    Surface(modifier = Modifier.fillMaxSize(), color = Color(0xFFF7F8FC)) {
        Box(modifier = Modifier.fillMaxSize()) {
            Column(
                modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp, vertical = 32.dp),
                verticalArrangement = Arrangement.spacedBy(18.dp),
            ) {
                Text("🤫", fontSize = 46.sp)
                Text("A quieter way to speak", fontSize = 30.sp, fontWeight = FontWeight.Bold)
                Text("OpenWhisper listens on your device, turns your words into clear text, and keeps your audio private.", color = Color(0xFF5F6472), fontSize = 16.sp)
                StepPill(phase, "Get ready", "Give OpenWhisper its on-device models and permissions.")

                when {
                    phase == 0 -> OnboardingCard("Preparing your private translator", "The first setup downloads the default speech and language models. This only happens once.") {
                        LinearProgressIndicator(progress = { overall }, modifier = Modifier.fillMaxWidth())
                        Text("${(overall * 100).toInt()}% · ${defaults.count { downloadProgress[it.id] == 1f }} of ${defaults.size} models ready", fontSize = 13.sp, color = Color(0xFF5F6472))
                        defaults.forEach { model -> ModelProgressLine(model, downloadProgress[model.id] ?: 0f) }
                        downloadError?.let {
                            Text(it, color = MaterialTheme.colorScheme.error, fontSize = 13.sp)
                            OutlinedButton(onClick = { retry++ }) { Text("Try again") }
                        }
                    }
                    phase == 1 -> OnboardingCard("Make it ready", "Allow the microphone and enable the OpenWhisper keyboard so dictation works wherever you type.") {
                        PermissionLine("Microphone", hasMic, if (hasMic) "Ready" else "Needed to hear you")
                        if (!hasMic) Button(onClick = {
                            if (micDenied) {
                                context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${context.packageName}")))
                            } else {
                                micLauncher.launch(Manifest.permission.RECORD_AUDIO)
                            }
                        }) { Text(if (micDenied) "Open microphone settings" else "Grant microphone access") }
                        PermissionLine("OpenWhisper keyboard", keyboardEnabled, if (keyboardEnabled) "Ready" else "Enable it in system settings")
                        if (!keyboardEnabled) Button(onClick = {
                            context.startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
                        }) { Text("Open keyboard settings") }
                        if (hasMic && keyboardEnabled) Button(onClick = { phase = 2 }) { Text("Continue") }
                    }
                    phase == 2 -> SpeechTestCard(
                        status = testStatus,
                        result = result,
                        recording = recording,
                        enabled = hasMic && !testing,
                        onToggle = {
                            if (!recording) {
                                recording = true
                                val started = recorder.start(
                                    scope,
                                    onError = { error ->
                                        scope.launch {
                                            recording = false
                                            testStatus = "Microphone unavailable: ${error.localizedMessage}"
                                        }
                                    },
                                    onLimitReached = {
                                        scope.launch {
                                            if (recording) testStatus = "Maximum length reached. Tap stop to transcribe."
                                        }
                                    },
                                )
                                if (started) testStatus = "Listening… tap stop when you’re done."
                                else recording = false
                            } else {
                                recording = false
                                testing = true
                                testStatus = "Transcribing your words…"
                                scope.launch {
                                    val pcm = recorder.stop()
                                    val listener = object : uniffi.openwhisper_mobile.ProgressListener {
                                        override fun onEvent(event: PipelineEvent) {
                                            if (event == PipelineEvent.REFINING) scope.launch { testStatus = "Polishing the translation…" }
                                        }
                                    }
                                    try {
                                        val res = Core.dictate(pcm, listener)
                                        result = res
                                        val usable = !res.wasSilent && isUsableTranscript(res.raw)
                                        testStatus = if (usable) "That worked — here’s your translation." else "I didn’t hear a clear sentence. Try once more."
                                        if (usable) phase = 3
                                    } catch (e: Exception) {
                                        testStatus = "Couldn’t translate that: ${e.localizedMessage}"
                                    } finally { testing = false }
                                }
                            }
                        },
                    )
                    else -> CompletionCard(result = result, onComplete = onComplete)
                }
                Spacer(Modifier.height(28.dp))
            }
            if (phase == 3) ConfettiBurst()
        }
    }
}

@Composable
private fun StepPill(phase: Int, title: String, subtitle: String) {
    Text("STEP ${minOf(phase + 1, 4)} OF 4  ·  $title", color = Color(0xFF4055B5), fontSize = 12.sp, fontWeight = FontWeight.Bold)
    Text(subtitle, fontSize = 14.sp, color = Color(0xFF5F6472))
}

@Composable
private fun OnboardingCard(title: String, subtitle: String, content: @Composable ColumnScope.() -> Unit) {
    Card(colors = CardDefaults.cardColors(containerColor = Color.White), shape = RoundedCornerShape(24.dp), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(title, fontSize = 21.sp, fontWeight = FontWeight.SemiBold)
            Text(subtitle, color = Color(0xFF5F6472), fontSize = 14.sp)
            content()
        }
    }
}

@Composable
private fun ModelProgressLine(model: ModelInfo, progress: Float) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(model.displayName, fontSize = 13.sp, fontWeight = FontWeight.Medium)
            Text(if (progress >= 1f) "Ready" else "${(progress * 100).toInt()}%", fontSize = 12.sp, color = Color(0xFF5F6472))
        }
        LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth())
    }
}

@Composable
private fun PermissionLine(label: String, ready: Boolean, detail: String) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(if (ready) "✓" else "○", color = if (ready) Color(0xFF2F8F62) else Color(0xFF7A7F8C), fontSize = 20.sp)
        Spacer(Modifier.width(10.dp))
        Column { Text(label, fontWeight = FontWeight.Medium); Text(detail, fontSize = 12.sp, color = Color(0xFF5F6472)) }
    }
}

@Composable
private fun SpeechTestCard(status: String, result: uniffi.openwhisper_mobile.TranscriptionResult?, recording: Boolean, enabled: Boolean, onToggle: () -> Unit) {
    OnboardingCard("Say something out loud", "This is a private test. Say a short sentence, then stop to see the translation appear here.") {
        Text(status, fontSize = 14.sp, color = Color(0xFF5F6472))
        Button(onClick = onToggle, enabled = enabled || recording, modifier = Modifier.fillMaxWidth()) { Text(if (recording) "■  Stop listening" else "🎙  Start listening") }
        result?.takeIf { !it.wasSilent && isUsableTranscript(it.raw) }?.let {
            Surface(color = Color(0xFFF0F3FF), shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("TRANSLATION", fontSize = 11.sp, color = Color(0xFF4055B5), fontWeight = FontWeight.Bold)
                    Text(if (it.refined.isNotBlank()) it.refined else it.raw, fontSize = 18.sp)
                }
            }
        }
    }
}

@Composable
private fun CompletionCard(result: uniffi.openwhisper_mobile.TranscriptionResult?, onComplete: () -> Unit) {
    OnboardingCard("You’re ready", "OpenWhisper heard you and returned a clear translation. The tutorial is complete.") {
        result?.takeIf { !it.wasSilent && isUsableTranscript(it.raw) }?.let {
            Text(if (it.refined.isNotBlank()) it.refined else it.raw, fontSize = 19.sp)
        }
        Button(onClick = onComplete, modifier = Modifier.fillMaxWidth()) { Text("Start using OpenWhisper") }
    }
}

@Composable
private fun ConfettiBurst() {
    val transition = rememberInfiniteTransition(label = "confetti")
    val progress by transition.animateFloat(0f, 1f, infiniteRepeatable(tween(1800, easing = LinearEasing), RepeatMode.Restart), label = "fall")
    Canvas(Modifier.fillMaxSize()) {
        val colors = listOf(Color(0xFF4055B5), Color(0xFFE76F51), Color(0xFFF2C94C), Color(0xFF2F8F62))
        repeat(28) { index ->
            val x = size.width * ((index * 37 % 100) / 100f)
            val y = size.height * ((progress + index / 28f) % 1f)
            val drift = sin((progress + index) * 4f) * 24f
            rotate((index * 17 + progress * 360f) % 360f, pivot = Offset(x + drift, y)) {
                drawRect(colors[index % colors.size], Offset(x + drift, y), Size(8f, 14f))
            }
        }
    }
}

@Composable
private fun ModelsScreen(modifier: Modifier = Modifier) {
    val context = LocalContext.current
    var tick by remember { mutableIntStateOf(0) }
    val models = remember(tick) { listModels() }
    Column(modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("On-device models", fontSize = 24.sp, fontWeight = FontWeight.Bold)
        Text("Models stay on this phone. Downloaded models are shared with the dictation keyboard.", color = Color(0xFF5F6472))
        models.forEach { ModelRow(it) { tick++ } }
    }
}

@Composable
private fun ModelRow(model: ModelInfo, onDownloaded: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var progress by remember { mutableStateOf<Float?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val downloaded = Core.isModelDownloaded(context, model.fileName)
    Card(Modifier.fillMaxWidth(), shape = RoundedCornerShape(18.dp)) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(7.dp)) {
            Text(model.displayName, fontWeight = FontWeight.Medium)
            Text("${model.sizeBytes / 1_000_000UL} MB", fontSize = 12.sp, color = Color(0xFF5F6472))
            when {
                downloaded -> Text("✓ Downloaded", color = Color(0xFF2F8F62))
                progress != null -> LinearProgressIndicator(progress = { progress ?: 0f }, modifier = Modifier.fillMaxWidth())
                else -> Button(onClick = {
                    progress = 0f
                    scope.launch {
                        try {
                            Core.downloadModel(context, model.id) { done, total -> if (total > 0) scope.launch { progress = done.toFloat() / total.toFloat() } }
                            onDownloaded()
                        } catch (e: Exception) { error = e.localizedMessage ?: "Download failed" }
                        finally { progress = null }
                    }
                }) { Text("Download") }
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, fontSize = 12.sp) }
        }
    }
}

@Composable
private fun DictateScreen(modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val recorder = remember { PcmRecorder(60) }
    var hasMic by remember { mutableStateOf(hasMicrophone(context)) }
    var recording by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf("Tap the mic, speak, tap again.") }
    var result by remember { mutableStateOf<uniffi.openwhisper_mobile.TranscriptionResult?>(null) }
    val micLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { hasMic = it }
    Column(modifier.fillMaxSize().padding(24.dp), verticalArrangement = Arrangement.spacedBy(18.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(20.dp))
        Text(status, color = Color(0xFF5F6472), fontSize = 14.sp)
        Button(enabled = !busy, onClick = {
            if (!hasMic) { micLauncher.launch(Manifest.permission.RECORD_AUDIO); return@Button }
            if (!recording) {
                recording = true
                val started = recorder.start(
                    scope,
                    onError = { error ->
                        scope.launch {
                            recording = false
                            status = "Microphone unavailable: ${error.localizedMessage}"
                        }
                    },
                    onLimitReached = {
                        scope.launch {
                            if (recording) status = "Maximum length reached. Tap stop to transcribe."
                        }
                    },
                )
                if (started) {
                    result = null
                    status = "Listening… tap to stop."
                } else recording = false
            } else {
                recording = false; busy = true; status = "Transcribing…"
                scope.launch {
                    try { val res = Core.dictate(recorder.stop(), null); result = res; status = if (res.wasSilent) "Heard only silence." else "Done." }
                    catch (e: Exception) { status = "Error: ${e.localizedMessage}" }
                    finally { busy = false }
                }
            }
        }) { Text(if (recording) "■ Stop" else "🎙 Record") }
        result?.let { res -> if (!res.wasSilent) Text(if (res.refined.isNotBlank()) res.refined else res.raw, fontSize = 20.sp) }
        Spacer(Modifier.weight(1f))
    }
}

@Composable
private fun SettingsScreen(modifier: Modifier = Modifier) {
    val context = LocalContext.current
    var config by remember { mutableStateOf(Core.loadConfig(context)) }
    var prompt by remember(config.refinePrompt) { mutableStateOf(config.refinePrompt) }
    Column(modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Text("Settings", fontSize = 24.sp, fontWeight = FontWeight.Bold)
        ToggleRow("Refine with local AI", config.useLlmRefinement) { config = config.copy(useLlmRefinement = it); Core.saveConfig(context, config) }
        ToggleRow("Fast paste (raw first, then refined)", config.fastPaste) { config = config.copy(fastPaste = it); Core.saveConfig(context, config) }
        HorizontalDivider()
        Text("Language", fontWeight = FontWeight.SemiBold)
        ToggleRow("Auto-detect English speech", config.language == "auto") { config = config.copy(language = if (it) "auto" else "en"); Core.saveConfig(context, config) }
        Text("The bundled Whisper models currently support English speech.", fontSize = 13.sp, color = Color(0xFF5F6472))
        OutlinedTextField(value = prompt, onValueChange = { prompt = it }, label = { Text("Refine prompt") }, modifier = Modifier.fillMaxWidth(), minLines = 4)
        Button(onClick = { config = config.copy(refinePrompt = prompt); Core.saveConfig(context, config) }) { Text("Save prompt") }
        OutlinedButton(onClick = { Core.pipeline.unload() }) { Text("Unload models from memory") }
        Button(onClick = { context.startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS)) }) { Text("Manage keyboard") }
    }
}

@Composable
private fun ToggleRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
        Text(label, modifier = Modifier.weight(1f))
        Switch(checked = checked, onCheckedChange = onChange)
    }
}

private fun hasMicrophone(context: android.content.Context): Boolean =
    ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

private fun isUsableTranscript(text: String): Boolean {
    val words = text.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (words.isEmpty()) return false
    val singleCharacterWords = words.count { it.codePointCount(0, it.length) == 1 }
    if (words.size >= 6 && singleCharacterWords >= 4 && singleCharacterWords * 2 >= words.size) return false

    val letters = text.filter { it.isLetterOrDigit() }
    if (letters.length < 24) return true
    val highestFrequency = letters.groupingBy { it }.eachCount().values.maxOrNull() ?: 0
    return highestFrequency.toDouble() / letters.length <= 0.55
}

private fun isKeyboardEnabled(context: android.content.Context): Boolean {
    val component = ComponentName(context, dev.openwhisper.mobile.ime.WhisperImeService::class.java)
    val manager = context.getSystemService(InputMethodManager::class.java)
    return manager?.enabledInputMethodList?.any { info ->
        info.packageName == component.packageName && info.serviceName == component.className
    } == true
}
