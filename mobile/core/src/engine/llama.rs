//! LLM refiner — ported from the desktop `llm_engine.rs`, trimmed for the
//! mobile default (LFM2-700M Q4_K_M). Greedy decode, 256-token cap, chat
//! template from GGUF metadata via the Jinja/OpenAI applicator with
//! thinking disabled (with the C-applicator fallback), and the same
//! output-cleaning defense as desktop.

use super::EngineError;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{AddBos, LlamaChatMessage, LlamaChatTemplate, LlamaModel};
use llama_cpp_2::openai::OpenAIChatTemplateParams;
use llama_cpp_2::sampling::LlamaSampler;
use std::num::NonZeroU32;
use std::sync::OnceLock;

// SAFETY: `LlamaContext` is `!Send` only because it wraps a raw pointer.
// All access is serialized by the Mutex in `LlmEngine`, and the model
// reference is genuinely `'static`.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

static BACKEND: OnceLock<LlamaBackend> = OnceLock::new();

fn backend() -> Result<&'static LlamaBackend, EngineError> {
    match BACKEND.get() {
        Some(b) => Ok(b),
        None => {
            let b = LlamaBackend::init().map_err(EngineError::load)?;
            // Concurrent inits are possible; the loser's backend is dropped
            // — same behavior as once_cell's get_or_try_init.
            let _ = BACKEND.set(b);
            Ok(BACKEND.get().expect("just set"))
        }
    }
}

/// Refinement context: dictations are short, keep the KV cache small —
/// phones feel memory pressure long before laptops do.
const N_CTX: u32 = 2048;
const MAX_NEW_TOKENS: i32 = 256;

struct Inner {
    model: &'static LlamaModel,
    ctx: llama_cpp_2::context::LlamaContext<'static>,
    chat_template: LlamaChatTemplate,
}

/// Owns the `Box<LlamaModel>` leaked to get a `'static` reference for
/// `LlamaContext`. Field order in [`LlmEngine`] (inner before owner) makes
/// Rust drop the context before the model allocation.
struct ModelOwner(*mut LlamaModel);

// SAFETY: heap-allocated, exclusively owned here; access is serialized by
// the Mutex around `Inner`.
unsafe impl Send for ModelOwner {}
unsafe impl Sync for ModelOwner {}

impl Drop for ModelOwner {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: constructed via Box::new + Box::leak; the context in
            // `inner` is dropped first (declared first).
            unsafe { drop(Box::from_raw(self.0)) };
        }
    }
}

pub struct LlmEngine {
    inner: std::sync::Mutex<Inner>,
    _model_owner: ModelOwner,
}

impl LlmEngine {
    pub fn load(model_path: &str, n_threads: i32) -> Result<Self, EngineError> {
        let backend = backend()?;
        let model_params = LlamaModelParams::default();
        let model = LlamaModel::load_from_file(backend, model_path, &model_params)
            .map_err(EngineError::load)?;

        // Leak the box first so the context can borrow a `'static` model —
        // same trick as the desktop engine.
        let model_box = Box::new(model);
        let model_ptr = &*model_box as *const LlamaModel as *mut LlamaModel;
        let model: &'static LlamaModel = Box::leak(model_box);

        let chat_template = model.chat_template(None).map_err(EngineError::load)?;

        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(N_CTX))
            .with_n_threads(n_threads.max(1));

        let ctx = model
            .new_context(backend, ctx_params)
            .map_err(EngineError::load)?;

        Ok(Self {
            inner: std::sync::Mutex::new(Inner {
                model,
                ctx,
                chat_template,
            }),
            _model_owner: ModelOwner(model_ptr),
        })
    }

    pub fn refine(&self, system_prompt: &str, raw: &str) -> Result<String, EngineError> {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Inner {
            model,
            ctx,
            chat_template,
        } = &mut *inner;

        let sys_trimmed = system_prompt.trim();
        let raw_trimmed = raw.trim();
        let user_content = format!("--- TRANSCRIPTION ---\n{raw_trimmed}\n--- END ---");
        let prompt = render_prompt(model, chat_template, sys_trimmed, &user_content)?;

        ctx.clear_kv_cache();

        // The chat template emits its own BOS — never add another.
        let prompt_tokens = model
            .str_to_token(&prompt, AddBos::Never)
            .map_err(EngineError::run)?;

        let n_prompt = prompt_tokens.len() as i32;
        if (n_prompt + MAX_NEW_TOKENS) as u32 > N_CTX {
            return Err(EngineError::run(format!(
                "prompt too long: prompt_tokens={n_prompt} max_new={MAX_NEW_TOKENS} ctx={N_CTX}"
            )));
        }

        let batch_cap = prompt_tokens.len().max(512);
        let mut batch = LlamaBatch::new(batch_cap, 1);
        let last_idx = prompt_tokens.len().saturating_sub(1);
        for (i, tok) in prompt_tokens.iter().enumerate() {
            batch
                .add(*tok, i as i32, &[0], i == last_idx)
                .map_err(EngineError::run)?;
        }
        ctx.decode(&mut batch).map_err(EngineError::run)?;

        // Greedy: deterministic, cheap, right for transcript cleanup.
        let mut sampler = LlamaSampler::greedy();

        let mut output = String::new();
        let mut n_cur = n_prompt;
        let max_cur = n_cur + MAX_NEW_TOKENS;

        while n_cur < max_cur {
            let token = sampler.sample(ctx, batch.n_tokens() - 1);
            sampler.accept(token);

            if model.is_eog_token(token) {
                break;
            }

            let piece = model
                .token_to_str(token, llama_cpp_2::model::Special::Plaintext)
                .unwrap_or_default();
            output.push_str(&piece);

            batch.clear();
            batch
                .add(token, n_cur, &[0], true)
                .map_err(EngineError::run)?;
            ctx.decode(&mut batch).map_err(EngineError::run)?;
            n_cur += 1;
        }

        Ok(clean(&output))
    }
}

fn render_prompt(
    model: &LlamaModel,
    chat_template: &LlamaChatTemplate,
    system_prompt: &str,
    user_content: &str,
) -> Result<String, EngineError> {
    let messages_json = serde_json::json!([
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": user_content},
    ])
    .to_string();

    let params = OpenAIChatTemplateParams {
        messages_json: &messages_json,
        tools_json: None,
        tool_choice: None,
        json_schema: None,
        grammar: None,
        reasoning_format: None,
        chat_template_kwargs: Some(r#"{"enable_thinking": false}"#),
        add_generation_prompt: true,
        use_jinja: true,
        parallel_tool_calls: false,
        enable_thinking: false,
        add_bos: false,
        add_eos: false,
        parse_tool_calls: false,
    };

    match model.apply_chat_template_oaicompat(chat_template, &params) {
        Ok(rendered) => Ok(rendered.prompt),
        Err(e) => {
            log::warn!("jinja chat template failed ({e}); falling back to C applicator");
            let messages = vec![
                LlamaChatMessage::new("system".to_string(), system_prompt.to_string())
                    .map_err(EngineError::run)?,
                LlamaChatMessage::new("user".to_string(), user_content.to_string())
                    .map_err(EngineError::run)?,
            ];
            model
                .apply_chat_template(chat_template, &messages, true)
                .map_err(EngineError::run)
        }
    }
}

/// Same cleaning as desktop: trim, strip thought-prefixes and wrapping
/// quotes, never touch internal quotes.
fn clean(s: &str) -> String {
    let s = s.trim();
    let s = strip_thought_prefix(s);
    let stripped = strip_wrapping(s, '"', '"')
        .or_else(|| strip_wrapping(s, '\u{201C}', '\u{201D}'))
        .unwrap_or(s);
    stripped.trim().to_string()
}

fn strip_thought_prefix(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("<think>") {
        if let Some(end) = rest.find("</think>") {
            return rest[end + "</think>".len()..].trim_start();
        }
    }
    if let Some(rest) = s.strip_prefix("<|channel>thought\n") {
        if let Some(end) = rest.find("<|") {
            return rest[end..]
                .trim_start_matches(|c: char| c != '>')
                .trim_start_matches('>')
                .trim_start();
        }
    }
    s
}

fn strip_wrapping(s: &str, open: char, close: char) -> Option<&str> {
    let mut chars = s.chars();
    let first = chars.next()?;
    let last = s.chars().next_back()?;
    if first == open && last == close && s.chars().count() >= 2 {
        let after_first = first.len_utf8();
        let before_last = s.len() - last.len_utf8();
        if after_first <= before_last {
            return Some(&s[after_first..before_last]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_strips_surrounding_whitespace() {
        assert_eq!(clean("  hello world  \n"), "hello world");
    }

    #[test]
    fn clean_strips_ascii_quotes() {
        assert_eq!(clean("\"hello world\""), "hello world");
    }

    #[test]
    fn clean_strips_smart_quotes() {
        assert_eq!(clean("\u{201C}hello world\u{201D}"), "hello world");
    }

    #[test]
    fn clean_preserves_internal_quotes() {
        assert_eq!(clean("He said \"hi\""), "He said \"hi\"");
    }

    #[test]
    fn clean_strips_think_block() {
        let raw = "<think>\nuser said um hello\n</think>\nHello.";
        assert_eq!(clean(raw), "Hello.");
    }

    #[test]
    fn clean_strips_gemma4_thought_prefix() {
        let raw = "<|channel>thought\nThe user wants me to clean this up.<|message|>Hello world.";
        assert_eq!(clean(raw), "Hello world.");
    }
}
