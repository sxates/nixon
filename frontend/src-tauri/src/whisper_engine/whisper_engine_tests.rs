use super::*;

/// Switching from one loaded Whisper model to another used to deadlock: `load_model`
/// held the `current_model` read guard across `unload_model()`, which waits for the
/// write lock. Loading a bogus file fails, but it must fail *promptly*.
#[tokio::test]
async fn switching_models_does_not_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    let engine = WhisperEngine::new_with_models_dir(Some(dir.path().to_path_buf())).unwrap();
    let bogus = dir.path().join("ggml-other.bin");
    std::fs::write(&bogus, b"not a model").unwrap();
    engine.available_models.write().await.insert(
        "other".to_string(),
        ModelInfo {
            name: "other".to_string(),
            path: bogus,
            size_mb: 0,
            accuracy: String::new(),
            speed: String::new(),
            status: ModelStatus::Available,
            description: String::new(),
        },
    );
    *engine.current_model.write().await = Some("first".to_string());

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        engine.load_model("other"),
    )
    .await;
    assert!(outcome.is_ok(), "load_model deadlocked switching models");
    assert_eq!(
        engine.current_model.read().await.as_deref(),
        None,
        "the previous model is unloaded before the new one loads"
    );
}
