//! Port of the "never sends a file that the rules exclude" test of engine.test.ts. It calls the indexing steps
//! directly, so the rules and the change are applied in the same order the watcher would apply them.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use super::{CodeSearch, CodeSearchOptions};
use crate::embed::{EmbedPurpose, Embedder};
use crate::error::Result;
use crate::git_excludes::GitEnv;
use crate::store::{SearchHit, SearchOptions, StoredChunk, VectorStore};

#[derive(Default)]
struct RecordingEmbedder {
    texts: Mutex<Vec<String>>,
}

impl Embedder for RecordingEmbedder {
    fn model(&self) -> &str {
        "fake-model"
    }

    fn embed(&self, texts: &[String], _purpose: EmbedPurpose) -> Result<Vec<Vec<f64>>> {
        self.texts.lock().unwrap_or_else(|p| p.into_inner()).extend(texts.iter().cloned());
        Ok(texts.iter().map(|_| vec![1.0]).collect())
    }
}

#[derive(Default)]
struct KeepingStore {
    files: Mutex<BTreeMap<String, String>>,
}

impl VectorStore for KeepingStore {
    fn file_hashes(&self) -> Result<BTreeMap<String, String>> {
        Ok(self.files.lock().unwrap_or_else(|p| p.into_inner()).clone())
    }

    fn replace_file(&self, path: &str, hash: &str, _chunks: &[StoredChunk]) -> Result<()> {
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path.to_string(), hash.to_string());
        Ok(())
    }

    fn remove_file(&self, path: &str) -> Result<()> {
        self.files.lock().unwrap_or_else(|p| p.into_inner()).remove(path);
        Ok(())
    }

    fn search(&self, _vector: &[f64], _options: SearchOptions) -> Result<Vec<SearchHit>> {
        Ok(Vec::new())
    }

    fn clear(&self) -> Result<()> {
        self.files.lock().unwrap_or_else(|p| p.into_inner()).clear();
        Ok(())
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap_or(path)).expect("folder");
    fs::write(path, text).expect("write");
}

#[test]
fn never_sends_a_file_that_the_rules_exclude_by_the_time_it_is_read() {
    let home = tempfile::tempdir().expect("home");
    let root = home.path().join("project");
    write(&root.join("src/a.ts"), "export const alpha = 1\n");
    write(&root.join("src/b.ts"), "export const beta = 2\n");
    let embedder = Arc::new(RecordingEmbedder::default());
    let store = Arc::new(KeepingStore::default());
    let options = CodeSearchOptions {
        extensions: Some(vec![".ts".to_string()]),
        watch: Some(false),
        git_env: Some(GitEnv {
            home: home.path().to_path_buf(),
            xdg_config_home: None,
            git_config_global: None,
        }),
        ..Default::default()
    };
    let engine =
        CodeSearch::new(root.clone(), embedder.clone(), store.clone(), options).expect("engine");
    engine.start().expect("start");

    // A new ignore rule and a change to the file it names arrive together: the rescan runs first.
    write(&root.join(".gitignore"), "src/b.ts\n");
    write(&root.join("src/b.ts"), "export const secret = 3\n");
    engine.inner_for_tests().index_all(false).expect("rescan");
    engine.inner_for_tests().apply_changes(&["src/b.ts".to_string()]).expect("apply");

    let kept: Vec<String> =
        store.files.lock().unwrap_or_else(|p| p.into_inner()).keys().cloned().collect();
    assert_eq!(kept, ["src/a.ts"]);
    let sent = embedder.texts.lock().unwrap_or_else(|p| p.into_inner()).join("\n");
    assert!(!sent.contains("secret"), "{sent}");
    engine.dispose().expect("dispose");
}
