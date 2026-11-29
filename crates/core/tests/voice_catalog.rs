//! Real Rust -> Python catalog roundtrip; listing must not initialize the TTS model.
#[cfg(windows)]
#[tokio::test]
async fn installed_worker_catalog_roundtrips_unicode_voice_names() {
    use pipeline_core::models::{LocalVoiceCatalog, WorkerEvent, WorkerRequest};
    use pipeline_core::worker::WorkerClient;
    let python = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../worker/.venv/Scripts/python.exe");
    // Worker dependencies are optional for Rust-only development environments.
    if !python.is_file() {
        return;
    }
    let mut worker = WorkerClient::spawn(&python, &["-m", "comic_worker"])
        .await
        .unwrap();
    for engine in ["edge", "vieneu"] {
        let event = worker
            .call(WorkerRequest {
                id: engine.into(),
                method: "tts_list_voices".into(),
                params: serde_json::json!({"engine":engine}),
            })
            .await
            .unwrap();
        let WorkerEvent::Result { ok: true, data, .. } = event else {
            panic!("Catalog failed: {event:?}");
        };
        let catalog: LocalVoiceCatalog = serde_json::from_value(data).unwrap();
        assert_eq!(catalog.engine, engine);
        if catalog.installed && !catalog.voices.is_empty() {
            assert!(catalog.voices.iter().any(|v| v.id == catalog.default_voice));
            if engine == "vieneu" {
                assert!(catalog.voices.iter().all(|v| v.id.starts_with("vieneu:")));
            }
        } else {
            assert!(catalog.message.is_some() || engine == "edge");
        }
    }
    worker.shutdown().await.unwrap();
}
