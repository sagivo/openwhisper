//! End-to-end smoke test of the mobile pipeline on the host:
//!   cargo run --release --features mobile-default --example dictate -- \
//!     <whisper-model> <llm-model> <wav-file> [--no-refine]
//!
//! Decodes a WAV to 16 kHz mono, runs the exact `DictationPipeline` the
//! iOS/Android apps call, and prints raw + refined text.

use openwhisper_mobile::config::Config;
use openwhisper_mobile::pipeline::DictationPipeline;

fn decode_wav_16k(path: &str) -> anyhow::Result<(Vec<f32>, u32)> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let samples: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .collect::<Result<Vec<i16>, _>>()?
            .iter()
            .map(|&s| s as f32 / 32768.0)
            .collect(),
        (hound::SampleFormat::Float, 32) => {
            reader.samples::<f32>().collect::<Result<Vec<f32>, _>>()?
        }
        other => anyhow::bail!("unsupported wav format: {other:?}"),
    };
    Ok((samples, spec.sample_rate))
}

fn simple_downmix_resample(samples: &[f32], sr: u32) -> Vec<f32> {
    if sr == 16_000 {
        return samples.to_vec();
    }
    // Linear interpolation only — fine for a smoke test.
    let ratio = sr as f64 / 16_000.0;
    let n = (samples.len() as f64 / ratio) as usize;
    (0..n)
        .map(|i| {
            let src = i as f64 * ratio;
            let i0 = src.floor() as usize;
            let i1 = (i0 + 1).min(samples.len() - 1);
            let t = (src - i0 as f64) as f32;
            samples[i0] * (1.0 - t) + samples[i1] * t
        })
        .collect()
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        anyhow::bail!("usage: dictate <whisper-model> <llm-model> <wav> [--no-refine]");
    }
    let whisper_path = &args[1];
    let llm_path = &args[2];
    let wav = &args[3];
    let no_refine = args.iter().any(|a| a == "--no-refine");

    let (raw_samples, sr) = match decode_wav_16k(wav) {
        Ok(v) => v,
        Err(e) => anyhow::bail!("wav decode: {e}"),
    };
    let samples = simple_downmix_resample(&raw_samples, sr);
    println!(
        "audio: {} samples @ {} Hz ({}s)",
        samples.len(),
        sr,
        samples.len() / 16_000
    );

    let mut config = Config::default();
    config.whisper_model_path = whisper_path.to_string();
    config.llm_model_path = if no_refine {
        String::new()
    } else {
        llm_path.to_string()
    };
    config.use_llm_refinement = !no_refine;

    let pipeline = DictationPipeline::new(config);
    let started = std::time::Instant::now();
    let result = match pipeline.transcribe(samples, None) {
        Ok(r) => r,
        Err(e) => anyhow::bail!("pipeline: {e}"),
    };
    let elapsed = started.elapsed();

    if result.was_silent {
        println!("RESULT: silence");
        return Ok(());
    }
    println!(
        "RAW     ({}): {}",
        elapsed.as_secs_f32().round(),
        result.raw
    );
    if !result.refined.is_empty() {
        println!("REFINED: {}", result.refined);
    }
    Ok(())
}
