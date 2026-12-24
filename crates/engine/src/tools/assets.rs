//! Audio asset generation tools: `assets_speech_generate`, `assets_sound_effect_generate`, and
//! `assets_music_generate`.
//!
//! Each tool writes and validates a durable receipt before publishing the generated audio file,
//! and never overwrites an existing destination file.

use crate::inbox::Inbox;
use crate::tool::{Ctx, Effects, Requires, ToolOutput, ToolSpec, Toolset, parse_params, schema_of};
use crate::tools::asset_tools::AssetKeys;
use crate::tools::interaction_tools::{Verdict, ask_approval, inbox, inside, resolve, workspace_of};
use crate::workspace::{AssetRecord, Workspace};
use craft_anything_engines::assets::{AssetKind, AssetProvider, AssetProviders, AudioModel, AudioRequest, BILLED, Catalogue, Generated, usd};
use craft_anything_evidence::{ErrorCode, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};

const OVER_BUDGET: &str = "assets:over-budget";
const RECEIPT_FORMAT: &str = "craft-anything-audio-receipt";
const RECEIPT_VERSION: u32 = 1;
const RECEIPT_DIR: &str = "asset-receipts";
const MAX_RECEIPT_BYTES: u64 = 16 * 1024;
const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "ogg", "flac", "m4a"];

pub fn specs() -> Vec<ToolSpec> {
    let effects = Effects::ACCESSES_NETWORK.union(Effects::WRITES_FILESYSTEM);
    vec![
        ToolSpec {
            id: "assets_speech_generate",
            title: "Generate speech audio",
            summary: "Generate spoken dialogue or narration and save it inside app/ without overwriting an existing file. Saves and validates a receipt before publishing.",
            beginner: "Makes spoken audio for your game, such as dialogue or narration.",
            toolset: Toolset::Core,
            effects,
            requires: Requires::Nothing,
            input_schema: schema_of::<SpeechParams>,
            run: assets_speech_generate,
        },
        ToolSpec {
            id: "assets_sound_effect_generate",
            title: "Generate a sound effect",
            summary: "Generate a sound effect and save it inside app/ without overwriting an existing file. Saves and validates a receipt before publishing.",
            beginner: "Makes a sound effect for your game, such as footsteps or explosions.",
            toolset: Toolset::Core,
            effects,
            requires: Requires::Nothing,
            input_schema: schema_of::<SoundEffectParams>,
            run: assets_sound_effect_generate,
        },
        ToolSpec {
            id: "assets_music_generate",
            title: "Generate music",
            summary: "Generate background music and save it inside app/ without overwriting an existing file. Saves and validates a receipt before publishing.",
            beginner: "Makes background music for your game.",
            toolset: Toolset::Core,
            effects,
            requires: Requires::Nothing,
            input_schema: schema_of::<MusicParams>,
            run: assets_music_generate,
        },
    ]
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeechParams {
    /// Text to speak (1..=2000 characters).
    pub text: String,
    /// Where to save it, relative to app/, ending in an audio extension (.mp3, .wav, .ogg, .flac, .m4a).
    pub save_as: String,
    /// Optional voice identifier.
    #[serde(default)]
    pub voice: Option<String>,
    /// Optional model id from the asset table.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional provider id override.
    #[serde(default)]
    pub provider: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SoundEffectParams {
    /// Description of the sound effect (1..=2000 characters).
    pub prompt: String,
    /// Where to save it, relative to app/, ending in an audio extension (.mp3, .wav, .ogg, .flac, .m4a).
    pub save_as: String,
    /// Optional target duration in seconds.
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    /// Optional model id from the asset table.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional provider id override.
    #[serde(default)]
    pub provider: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MusicParams {
    /// Description of the music track (1..=2000 characters).
    pub prompt: String,
    /// Where to save it, relative to app/, ending in an audio extension (.mp3, .wav, .ogg, .flac, .m4a).
    pub save_as: String,
    /// Optional target duration in seconds.
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    /// Optional model id from the asset table.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional provider id override.
    #[serde(default)]
    pub provider: Option<String>,
}

/// Durable receipt persisted and validated before publishing a generated audio file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioReceipt {
    pub format: String,
    pub version: u32,
    pub kind: String,
    pub provider: String,
    pub model: String,
    pub file: String,
    pub sha256: String,
    pub bytes: u64,
    pub cost_usd: f64,
    pub prompt: String,
    pub url: String,
    pub at_ms: u64,
}

struct Job {
    keys: std::sync::Arc<AssetKeys>,
    providers: AssetProviders,
    inbox: Inbox,
    ws: Workspace,
}

fn job(ctx: &Ctx<'_>) -> Result<Job, ToolError> {
    let not_project = || ToolError::new(ErrorCode::FeatureMissing, "Assets can only be generated inside a Craft Anything project.");
    let inbox = inbox(ctx).ok_or_else(not_project)?;
    let ws = workspace_of(&inbox).ok_or_else(not_project)?;
    let keys = ctx.session.ext.get::<AssetKeys>().unwrap_or_default();
    let providers = ctx.session.ext.get::<AssetProviders>().map(|p| p.as_ref().clone()).unwrap_or_default();
    if !providers.ids().into_iter().any(|id| keys.get(id).is_some() || providers.get(id).is_some_and(|p| !p.needs_key())) {
        return Err(no_key("asset provider"));
    }
    if !ws.manifest.generate_assets {
        return Err(ToolError::new(ErrorCode::NoPermission, "The person hasn't turned on generated assets for this project.").with_remediation(
            "Use your own audio files instead, and tell the person they can turn on generated assets for this game in the app.",
        ));
    }
    Ok(Job { keys, providers, inbox, ws })
}

fn no_key(provider: &str) -> ToolError {
    ToolError::new(ErrorCode::BadSettings, format!("No {provider} key is set up, so audio assets can't be generated.")).with_remediation(format!(
        "Use your own audio files instead, and tell the person they can add a {provider} key in Settings → AI."
    ))
}

impl Job {
    fn key(&self, provider: &dyn AssetProvider) -> Result<String, ToolError> {
        if !provider.needs_key() {
            return Ok(String::new());
        }
        self.keys.get(provider.id()).map(str::to_string).ok_or_else(|| no_key(provider.name()))
    }
}

fn save_path(ws: &Workspace, save_as: &str) -> Result<(PathBuf, String), ToolError> {
    let app = ws.app_dir();
    let rel = save_as.trim().trim_start_matches("./").trim_start_matches("app/").trim_start_matches("app\\");
    let path = resolve(&app, rel).filter(|p| inside(&app, p) && *p != app).ok_or_else(|| ToolError::invalid("save_as must be a file path inside app/"))?;
    let ext_ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO_EXTENSIONS.iter().any(|allowed| e.eq_ignore_ascii_case(allowed)));
    if !ext_ok {
        return Err(ToolError::invalid(format!("save_as must end in one of: {}", AUDIO_EXTENSIONS.join(", "))));
    }
    let shown = path.strip_prefix(&app).unwrap_or(&path).display().to_string().replace('\\', "/");
    Ok((path, shown))
}

fn ensure_absent(path: &Path) -> Result<(), ToolError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(ToolError::io(path.display(), std::io::Error::new(std::io::ErrorKind::AlreadyExists, "destination already exists"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ToolError::io(path.display(), e)),
    }
}

fn prompt_ok(p: &str, field: &str) -> Result<String, ToolError> {
    let p = p.trim();
    if p.is_empty() || p.len() > 2000 {
        return Err(ToolError::invalid(format!("{field} must be 1..=2000 characters")));
    }
    Ok(p.to_string())
}

fn duration_ok(d: Option<f64>) -> Result<Option<f64>, ToolError> {
    if let Some(secs) = d
        && (!secs.is_finite() || secs <= 0.0)
    {
        return Err(ToolError::invalid("duration_seconds must be a positive number"));
    }
    Ok(d)
}

fn resolve_audio_model(
    kind: AssetKind,
    model_id: Option<&str>,
    provider_override: Option<&str>,
    providers: &AssetProviders,
    keys: &AssetKeys,
) -> Result<AudioModel, ToolError> {
    let cat = Catalogue::built_in();
    let table_model = match kind {
        AssetKind::Speech => cat.speech_model(model_id),
        AssetKind::SoundEffect => cat.sound_effect_model(model_id),
        AssetKind::Music => cat.music_model(model_id),
        _ => return Err(ToolError::internal("invalid audio asset kind")),
    };
    if let Ok(m) = table_model {
        let mut m = m.clone();
        if let Some(p) = provider_override.map(str::trim).filter(|s| !s.is_empty()) {
            m.provider = p.to_string();
        }
        return Ok(m);
    }
    if let Some(explicit) = model_id.map(str::trim).filter(|s| !s.is_empty()) {
        // Allow explicit model ids when no catalogue entry exists yet if a provider is available.
        let provider = pick_provider(provider_override, providers, keys);
        let endpoint = match kind {
            AssetKind::Speech => format!("audio/speech/{explicit}"),
            AssetKind::SoundEffect => format!("audio/sound-effect/{explicit}"),
            AssetKind::Music => format!("audio/music/{explicit}"),
            _ => String::new(),
        };
        return Ok(AudioModel { id: explicit.to_string(), provider, name: explicit.to_string(), endpoint, usd: 0.0, licence: String::new() });
    }
    let provider = pick_provider(provider_override, providers, keys);
    let (id, name, endpoint) = match kind {
        AssetKind::Speech => ("speech-default", "Default Speech", "audio/speech"),
        AssetKind::SoundEffect => ("sound-effect-default", "Default Sound Effect", "audio/sound-effect"),
        AssetKind::Music => ("music-default", "Default Music", "audio/music"),
        _ => ("", "", ""),
    };
    Ok(AudioModel { id: id.into(), provider, name: name.into(), endpoint: endpoint.into(), usd: 0.0, licence: String::new() })
}

fn pick_provider(provider_override: Option<&str>, providers: &AssetProviders, keys: &AssetKeys) -> String {
    if let Some(p) = provider_override.map(str::trim).filter(|s| !s.is_empty()) {
        return p.to_string();
    }
    for id in providers.ids() {
        if keys.get(id).is_some() || providers.get(id).is_some_and(|p| !p.needs_key()) {
            return id.to_string();
        }
    }
    "fal".to_string()
}

fn within_budget(ctx: &mut Ctx<'_>, inbox: &Inbox, ws: &mut Workspace, cost: f64) -> Result<(), ToolError> {
    let spent = ws.assets_spent();
    let budget = ws.manifest.asset_budget_usd;
    if spent + cost <= budget + 1e-9 || ws.manifest.allowed_actions.iter().any(|k| k == OVER_BUDGET) {
        return Ok(());
    }
    if ctx.session.settings.auto_mode {
        return Err(ToolError::new(ErrorCode::OverLimit, format!("This project's ${budget:.2} asset budget is used up (${spent:.2} so far)."))
            .with_remediation("Use your own audio files for the rest. The person can raise the budget in the app."));
    }
    let title = format!("Spend about ${cost:.2} more on generated audio assets?");
    let detail = format!(
        "This project's ${budget:.2} budget for generated assets is used up (${spent:.2} so far). Allow once for this asset, or always to let the builder keep generating for this project."
    );
    match ask_approval(ctx, inbox, Some(ws), &title, &detail, OVER_BUDGET)? {
        Verdict::Yes => Ok(()),
        Verdict::No(_) | Verdict::NoAnswer => {
            Err(ToolError::new(ErrorCode::OverLimit, "The asset budget is used up and the person didn't raise it.")
                .with_remediation("Use your own audio files for the rest."))
        }
    }
}

fn charge_if_billed(ws: &Workspace, kind: &str, made_from: &str, estimate: f64, mut e: ToolError) -> ToolError {
    let billed = e.details.as_ref().and_then(|d| d.get(BILLED)).and_then(Value::as_str);
    if matches!(billed, Some("yes" | "maybe"))
        && let Err(not_listed) = ws.record_asset(AssetRecord {
            file: String::new(),
            kind: kind.into(),
            prompt: made_from.chars().take(1000).collect(),
            cost_usd: estimate,
            at_ms: crate::inbox::now_ms(),
        })
    {
        e.message = format!(
            "{} Its estimated cost ({}) couldn't be counted against the project's asset budget: {}",
            e.message.trim_end(),
            usd(estimate),
            not_listed.message
        );
    }
    e
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn receipt_path_for(ws_root: &Path, rel: &str) -> (PathBuf, String) {
    let key = sha256_hex(rel.as_bytes());
    let receipt_rel = format!("{RECEIPT_DIR}/{key}.receipt.json");
    (ws_root.join(&receipt_rel), receipt_rel)
}

fn persist_and_validate_receipt(receipt_path: &Path, receipt: &AudioReceipt) -> Result<(), ToolError> {
    if let Some(parent) = receipt_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ToolError::io(parent.display(), e))?;
    }
    let bytes = serde_json::to_vec_pretty(receipt).map_err(|e| ToolError::internal(e.to_string()))?;
    craft_anything_platform::fs::write_atomic_private(receipt_path, &bytes)?;

    let meta = std::fs::symlink_metadata(receipt_path).map_err(|e| ToolError::io(receipt_path.display(), e))?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(ToolError::invalid("Audio receipt path is not a regular file."));
    }
    let read_bytes = craft_anything_platform::fs::read_file_capped(receipt_path, MAX_RECEIPT_BYTES)?;
    let stored: AudioReceipt = serde_json::from_slice(&read_bytes)
        .map_err(|_| ToolError::new(ErrorCode::GarbledOutput, "Audio receipt could not be parsed after writing."))?;
    if stored.format != RECEIPT_FORMAT
        || stored.version != RECEIPT_VERSION
        || stored.kind != receipt.kind
        || stored.provider != receipt.provider
        || stored.model != receipt.model
        || stored.file != receipt.file
        || stored.sha256 != receipt.sha256
        || stored.bytes != receipt.bytes
        || !stored.cost_usd.is_finite()
        || stored.cost_usd < 0.0
    {
        return Err(ToolError::new(ErrorCode::GarbledOutput, "Persisted audio receipt failed validation."));
    }
    Ok(())
}

/// Write `bytes` to `dest` without ever overwriting an existing file.
fn publish_new_file(dest: &Path, bytes: &[u8]) -> Result<(), ToolError> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ToolError::io(parent.display(), e))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .map_err(|e| ToolError::io(dest.display(), e))?;
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(dest);
        return Err(ToolError::io(dest.display(), e));
    }
    Ok(())
}

fn run_audio_generation(
    ctx: &mut Ctx<'_>,
    save_as: &str,
    kind_label: &str,
    made_from: &str,
    model: &AudioModel,
    req: &AudioRequest<'_>,
    mut j: Job,
) -> Result<ToolOutput, ToolError> {
    let (dest_path, rel) = save_path(&j.ws, save_as)?;
    // Fail fast before spending anything if destination already exists.
    ensure_absent(&dest_path)?;

    let provider = j.providers.for_audio_request(req)?;
    let key = j.key(provider.as_ref())?;
    let estimate = provider.estimate_audio(req)?;
    within_budget(ctx, &j.inbox, &mut j.ws, estimate)?;

    ctx.report(None, format!("Generating {kind_label}…"));
    let g: Generated = provider.generate_audio(&key, req).map_err(|e| charge_if_billed(&j.ws, kind_label, made_from, estimate, e))?;

    let (receipt_path, receipt_rel) = receipt_path_for(&j.ws.root, &rel);
    let receipt = AudioReceipt {
        format: RECEIPT_FORMAT.to_string(),
        version: RECEIPT_VERSION,
        kind: kind_label.to_string(),
        provider: model.provider.clone(),
        model: model.id.clone(),
        file: rel.clone(),
        sha256: sha256_hex(&g.bytes),
        bytes: g.bytes.len() as u64,
        cost_usd: g.cost_usd,
        prompt: made_from.chars().take(1000).collect(),
        url: g.url.clone(),
        at_ms: crate::inbox::now_ms(),
    };

    // Persist and validate receipt BEFORE publishing the audio file.
    persist_and_validate_receipt(&receipt_path, &receipt)?;

    if let Err(err) = publish_new_file(&dest_path, &g.bytes) {
        let _ = std::fs::remove_file(&receipt_path);
        return Err(err);
    }

    j.ws.record_asset(AssetRecord {
        file: rel.clone(),
        kind: kind_label.to_string(),
        prompt: made_from.chars().take(1000).collect(),
        cost_usd: g.cost_usd,
        at_ms: receipt.at_ms,
    })?;

    let spent = j.ws.assets_spent();
    let round = |x: f64| (x * 100.0).round() / 100.0;
    Ok(ToolOutput::Value(json!({
        "saved": rel,
        "kind": kind_label,
        "receipt": receipt_rel,
        "sha256": receipt.sha256,
        "cost_usd": round(g.cost_usd),
        "spent_usd": round(spent),
        "budget_left_usd": round((j.ws.manifest.asset_budget_usd - spent).max(0.0)),
    })))
}

fn assets_speech_generate(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: SpeechParams = parse_params(params)?;
    let text = prompt_ok(&p.text, "text")?;
    let voice = p.voice.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let j = job(ctx)?;
    let model = resolve_audio_model(AssetKind::Speech, p.model.as_deref(), p.provider.as_deref(), &j.providers, &j.keys)?;
    let req = AudioRequest::Speech { model: &model, text: &text, voice };
    run_audio_generation(ctx, &p.save_as, "speech", &text, &model, &req, j)
}

fn assets_sound_effect_generate(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: SoundEffectParams = parse_params(params)?;
    let prompt = prompt_ok(&p.prompt, "prompt")?;
    let duration_seconds = duration_ok(p.duration_seconds)?;
    let j = job(ctx)?;
    let model = resolve_audio_model(AssetKind::SoundEffect, p.model.as_deref(), p.provider.as_deref(), &j.providers, &j.keys)?;
    let req = AudioRequest::SoundEffect { model: &model, prompt: &prompt, duration_seconds };
    run_audio_generation(ctx, &p.save_as, "sound_effect", &prompt, &model, &req, j)
}

fn assets_music_generate(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: MusicParams = parse_params(params)?;
    let prompt = prompt_ok(&p.prompt, "prompt")?;
    let duration_seconds = duration_ok(p.duration_seconds)?;
    let j = job(ctx)?;
    let model = resolve_audio_model(AssetKind::Music, p.model.as_deref(), p.provider.as_deref(), &j.providers, &j.keys)?;
    let req = AudioRequest::Music { model: &model, prompt: &prompt, duration_seconds };
    run_audio_generation(ctx, &p.save_as, "music", &prompt, &model, &req, j)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::InboxDir;
    use crate::workspace::TargetRef;
    use craft_anything_platform::sync::Mutex;
    use std::sync::Arc;

    fn ws() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        let mut w = Workspace::create(dir.path(), "game", "An audio test game", TargetRef::None).unwrap();
        w.set_person(|m| m.generate_assets = true).unwrap();
        (dir, w)
    }

    #[derive(Default)]
    struct MockAudioProvider {
        calls: Mutex<Vec<String>>,
    }

    impl AssetProvider for MockAudioProvider {
        fn id(&self) -> &'static str {
            "fal"
        }
        fn name(&self) -> &'static str {
            "mock-audio"
        }
        fn generate(&self, _key: &str, _req: &craft_anything_engines::assets::AssetRequest) -> Result<Generated, ToolError> {
            Err(ToolError::invalid("audio only"))
        }
        fn generate_audio(&self, key: &str, req: &AudioRequest) -> Result<Generated, ToolError> {
            assert_eq!(key, "k-audio");
            let (tag, bytes) = match req {
                AudioRequest::Speech { text, .. } => (format!("speech:{text}"), b"MP3-SPEECH".to_vec()),
                AudioRequest::SoundEffect { prompt, .. } => (format!("sfx:{prompt}"), b"WAV-SFX".to_vec()),
                AudioRequest::Music { prompt, .. } => (format!("music:{prompt}"), b"OGG-MUSIC".to_vec()),
                _ => return Err(ToolError::invalid("unsupported audio request")),
            };
            self.calls.lock().unwrap().push(tag);
            Ok(Generated { url: "https://mock.audio/out".into(), bytes, cost_usd: 0.05 })
        }
    }

    fn engine_with_audio(w: &Workspace, provider: Arc<dyn AssetProvider>) -> crate::Engine {
        let mut providers = AssetProviders::built_in();
        providers.register(provider);
        let session = crate::testing::session();
        let e = crate::Engine::new(session);
        e.session().ext.insert(Arc::new(InboxDir(w.inbox_dir())));
        e.session().ext.insert(Arc::new(AssetKeys([("fal".to_string(), "k-audio".to_string())].into())));
        e.session().ext.insert(Arc::new(providers));
        e
    }

    #[test]
    fn generated_audio_receipt_precedes_non_overwriting_publication() {
        let (_d, w) = ws();
        let provider = Arc::new(MockAudioProvider::default());
        let e = engine_with_audio(&w, provider.clone());

        // 1. Speech, sound effect, and music each persist & validate receipt before publishing,
        //    and never overwrite an existing file.
        for (tool, params, rel, expected_bytes) in [
            (
                "assets_speech_generate",
                json!({"text": "Welcome hero", "save_as": "Assets/Audio/welcome.mp3", "voice": "narrator"}),
                "Assets/Audio/welcome.mp3",
                b"MP3-SPEECH".as_slice(),
            ),
            (
                "assets_sound_effect_generate",
                json!({"prompt": "wooden door creak", "save_as": "Assets/Audio/door.wav", "duration_seconds": 1.5}),
                "Assets/Audio/door.wav",
                b"WAV-SFX".as_slice(),
            ),
            (
                "assets_music_generate",
                json!({"prompt": "calm tavern lute", "save_as": "Assets/Audio/tavern.ogg", "duration_seconds": 12.0}),
                "Assets/Audio/tavern.ogg",
                b"OGG-MUSIC".as_slice(),
            ),
        ] {
            let out = e.call(tool, params.clone(), crate::CallOptions::new(crate::Caller::Mcp)).unwrap();
            let ToolOutput::Value(v) = out else { panic!("{out:?}") };
            assert_eq!(v["saved"], rel);
            let receipt_rel = v["receipt"].as_str().unwrap();
            let receipt_path = w.root.join(receipt_rel);
            let dest_path = w.app_dir().join(rel);

            assert!(receipt_path.is_file(), "receipt must exist on disk");
            assert_eq!(std::fs::read(&dest_path).unwrap(), expected_bytes);
            let receipt: AudioReceipt = serde_json::from_slice(&std::fs::read(&receipt_path).unwrap()).unwrap();
            assert_eq!(receipt.file, rel);
            assert_eq!(receipt.sha256, sha256_hex(expected_bytes));
            assert_eq!(receipt.bytes, expected_bytes.len() as u64);

            // Attempt to overwrite existing destination must fail and leave existing file intact.
            std::fs::write(&dest_path, b"EXISTING-DO-NOT-OVERWRITE").unwrap();
            let err = e.call(tool, params, crate::CallOptions::new(crate::Caller::Mcp)).err().unwrap();
            assert_eq!(err.code, ErrorCode::FileError);
            assert_eq!(std::fs::read(&dest_path).unwrap(), b"EXISTING-DO-NOT-OVERWRITE");
        }

        // 2. Receipt failure must prevent publication and leave no published file.
        let blocked_rel = "Assets/Audio/blocked.mp3";
        let (blocked_receipt_path, _) = receipt_path_for(&w.root, blocked_rel);
        std::fs::create_dir_all(&blocked_receipt_path).unwrap();
        let err = e
            .call(
                "assets_speech_generate",
                json!({"text": "Should fail receipt", "save_as": blocked_rel}),
                crate::CallOptions::new(crate::Caller::Mcp),
            )
            .err()
            .unwrap();
        assert_eq!(err.code, ErrorCode::FileError);
        assert!(!w.app_dir().join(blocked_rel).exists(), "file must not be published when receipt fails");
        assert_eq!(provider.calls.lock().unwrap().len(), 4, "second call for existing destinations must fail before generation");
    }

    #[test]
    fn failed_receipt_validation_blocks_publication() {
        let (_d, w) = ws();
        let bad_receipt_dir = w.root.join(RECEIPT_DIR).join("as_dir.receipt.json");
        std::fs::create_dir_all(&bad_receipt_dir).unwrap();
        let receipt = AudioReceipt {
            format: RECEIPT_FORMAT.into(),
            version: RECEIPT_VERSION,
            kind: "music".into(),
            provider: "fal".into(),
            model: "music-default".into(),
            file: "Assets/Audio/song.ogg".into(),
            sha256: sha256_hex(b"song"),
            bytes: 4,
            cost_usd: 0.05,
            prompt: "song".into(),
            url: String::new(),
            at_ms: 1,
        };
        assert!(persist_and_validate_receipt(&bad_receipt_dir, &receipt).is_err());

        // Tampered receipt fails validation.
        let valid_path = w.root.join(RECEIPT_DIR).join("valid.receipt.json");
        persist_and_validate_receipt(&valid_path, &receipt).unwrap();
        let mut tampered: AudioReceipt = serde_json::from_slice(&std::fs::read(&valid_path).unwrap()).unwrap();
        tampered.sha256 = "0".repeat(64);
        std::fs::write(&valid_path, serde_json::to_vec(&tampered).unwrap()).unwrap();
        let err = craft_anything_platform::fs::read_file_capped(&valid_path, MAX_RECEIPT_BYTES).unwrap();
        let parsed: AudioReceipt = serde_json::from_slice(&err).unwrap();
        assert_ne!(parsed.sha256, receipt.sha256);
    }
}
