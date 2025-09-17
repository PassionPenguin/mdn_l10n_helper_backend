use axum::{routing::get, Router, Json, extract::Query};
use serde::{Deserialize, Serialize};
use tower_http::cors::{CorsLayer, Any};
use std::sync::Arc;
use anyhow::Result;
use std::process::Command;
use std::path::PathBuf;
// removed unused regex import

#[derive(Clone)]
struct AppState {
    repo_root: Arc<String>,            // translated-content repo root
    source_repo_root: Arc<String>,     // content repo root
    source_locale: String,
    base_ref: String,
    is_production: bool,
}

pub async fn app() -> Result<Router> {
    let repo_root = match std::env::var("REPO_ROOT") {
        Ok(s) if !s.is_empty() => s,
        _ => "../translated-content".to_string(),
    };
    let source_repo_root = match std::env::var("SOURCE_REPO_ROOT") {
        Ok(s) if !s.is_empty() => s,
        _ => "../content".to_string(),
    };
    let source_locale = match std::env::var("SOURCE_LOCALE") {
        Ok(s) if !s.is_empty() => s,
        _ => "en-us".to_string(),
    };
    let base_ref = match std::env::var("BASE_REF") {
        Ok(s) if !s.is_empty() => s,
        _ => "origin/main".to_string(),
    };
    let is_production = std::env::var("PRODUCTION").unwrap_or_default() == "true";

    if !is_production {
        eprintln!("REPO_ROOT env: {:?}", std::env::var("REPO_ROOT"));
        eprintln!("repo_root: {}", repo_root);
        eprintln!("SOURCE_REPO_ROOT env: {:?}", std::env::var("SOURCE_REPO_ROOT"));
        eprintln!("source_repo_root: {}", source_repo_root);
    }

    let state = AppState { repo_root: Arc::new(repo_root), source_repo_root: Arc::new(source_repo_root), source_locale, base_ref, is_production };

    let router = Router::new()
        .route("/health", get(health))
        .route("/api/changes", get(list_changes))
        .route("/api/diff", get(get_diff))
        .with_state(state)
        .layer(CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any));

    Ok(router)
}

async fn health() -> &'static str { "ok" }

#[derive(Deserialize)]
struct ChangesParams { locale: String }

#[derive(Serialize)]
struct ChangeEntry {
    path: String,
    status: String,
    source_exists: bool,
    translation_exists: bool,
}

async fn list_changes(Query(q): Query<ChangesParams>, axum::extract::State(state): axum::extract::State<AppState>) -> Json<serde_json::Value> {
    let repo = PathBuf::from(state.repo_root.as_str());
    let source_repo = PathBuf::from(state.source_repo_root.as_str());
    let locale_prefix = format!("files/{}/", q.locale.to_lowercase());

    if !state.is_production {
        eprintln!("repo: {}", repo.display());
        eprintln!("repo .git exists: {}", repo.join(".git").exists());
        if let Ok(abs) = repo.canonicalize() {
            eprintln!("Absolute repo path: {}", abs.display());
        } else {
            eprintln!("Failed to canonicalize repo path: {:?}", repo.canonicalize().err());
        }
    }

    // Run git status --porcelain -- <locale_prefix> to include untracked files
    let output = Command::new("git")
        .arg("-C")
        .arg(repo.as_os_str())
        .arg("status")
        .arg("--porcelain")
        // .arg("--")
        // .arg(&locale_prefix)
        .output();

    let mut changes: Vec<ChangeEntry> = Vec::new();
    match output {
        Ok(out) => {
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if !state.is_production {
                    eprintln!("Git command successful. Output:\n{}", stdout);
                }
                for line in stdout.lines() {
                    if !state.is_production {
                        eprintln!("Processing line: '{}'", line);
                    }
                    // Format: <STATUS> <path> (porcelain format)
                    if let Some((status_part, path_part)) = line.split_once(' ') {
                        let status = status_part.trim();
                        let path = path_part.trim();
                        let full_path = repo.join(path);
                        let is_index_md = path.ends_with("index.md");
                        let is_untracked_dir_with_index = status == "??" && full_path.is_dir() && full_path.join("index.md").exists();
                        if !state.is_production {
                            eprintln!("status: '{}', path: '{}', is_index_md: {}, is_untracked_dir_with_index: {}", status, path, is_index_md, is_untracked_dir_with_index);
                        }
                        if is_index_md || is_untracked_dir_with_index {
                            // remove locale prefix and trailing index.md for canonical path (directory path)
                            let rel = path.strip_prefix(&locale_prefix).unwrap_or(path);
                            let canonical = rel.trim_end_matches("index.md").trim_end_matches('/');
                            let source_exists = source_repo.join("files").join(&state.source_locale).join(canonical).join("index.md").exists();
                            let translation_exists = repo.join(&locale_prefix).join(canonical).join("index.md").exists();
                            if !state.is_production {
                                eprintln!("Including path: '{}', canonical: '{}', source_exists: {}, translation_exists: {}", path, canonical, source_exists, translation_exists);
                            }
                            changes.push(ChangeEntry { path: canonical.to_string(), status: status.to_string(), source_exists, translation_exists });
                        }
                    } else {
                        if !state.is_production {
                            eprintln!("Failed to split line: '{}'", line);
                        }
                    }
                }
            } else {
                if !state.is_production {
                    eprintln!("Git command failed with status: {}", out.status);
                }
                return Json(serde_json::json!({"error": format!("git status failed: {}", out.status)}));
            }
        }
        Err(e) => {
            if !state.is_production {
                eprintln!("Failed to run git command: {}", e);
            }
            return Json(serde_json::json!({"error": format!("failed to run git: {}", e)}));
        }
    }

    Json(serde_json::json!({ "changes": changes, "locale": q.locale, "base_ref": state.base_ref }))
}

#[derive(Deserialize)]
struct DiffParams { locale: String, path: String }

async fn get_diff(Query(q): Query<DiffParams>, axum::extract::State(state): axum::extract::State<AppState>) -> Json<serde_json::Value> {
    let translation_repo_root = PathBuf::from(state.repo_root.as_str());
    let source_repo_root = PathBuf::from(state.source_repo_root.as_str());
    let source_path = source_repo_root.join("files").join(&state.source_locale).join(&q.path).join("index.md");
    let translation_path = translation_repo_root.join("files").join(&q.locale.to_lowercase()).join(&q.path).join("index.md");

    let source_content = std::fs::read_to_string(&source_path).unwrap_or_default();
    let translation_content = std::fs::read_to_string(&translation_path).unwrap_or_default();

    // produce unified diff
    let mut diff_output = String::new();
    for d in diff::lines(&source_content, &translation_content) {
        use diff::Result::*;
        match d {
            Left(l) => { diff_output.push_str("- "); diff_output.push_str(l); diff_output.push('\n'); },
            Right(r) => { diff_output.push_str("+ "); diff_output.push_str(r); diff_output.push('\n'); },
            Both(b, _) => { diff_output.push_str("  "); diff_output.push_str(b); diff_output.push('\n'); }
        }
    }

    let source_meta = std::fs::metadata(&source_path).ok();
    let translation_meta = std::fs::metadata(&translation_path).ok();
    let src_mtime = source_meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|e| e.as_secs());
    let trans_mtime = translation_meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|e| e.as_secs());

    // Get source commit hash
    let source_commit = if source_path.exists() {
        let output = Command::new("git")
            .arg("-C")
            .arg(&source_repo_root)
            .arg("log")
            .arg("-1")
            .arg("--format=%H")
            .arg("--")
            .arg(format!("files/{}/{}/index.md", state.source_locale, q.path))
            .output();

        match output {
            Ok(out) if out.status.success() => {
                let commit_hash = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !state.is_production {
                    eprintln!("Source commit query successful for path '{}': {}", q.path, commit_hash);
                }
                commit_hash
            }
            Ok(out) => {
                if !state.is_production {
                    eprintln!("Source commit query failed for path '{}' with status: {}", q.path, out.status);
                    if !out.stderr.is_empty() {
                        eprintln!("Git stderr: {}", String::from_utf8_lossy(&out.stderr));
                    }
                }
                String::new()
            }
            Err(e) => {
                if !state.is_production {
                    eprintln!("Failed to run git command for source commit '{}': {}", q.path, e);
                }
                String::new()
            }
        }
    } else {
        if !state.is_production {
            eprintln!("Source file does not exist for path '{}', skipping commit query", q.path);
        }
        String::new()
    };

    if !state.is_production {
        eprintln!("Returning diff response for path '{}' with source_commit: {}", q.path, source_commit);
    }

    Json(serde_json::json!({
        "path": q.path,
        "locale": q.locale,
        "source": {
            "content": source_content,
            "exists": source_path.exists(),
            "size": source_meta.as_ref().map(|m| m.len()).unwrap_or(0),
            "age_secs": src_mtime,
            "source_commit": source_commit
        },
        "translation": {
            "content": translation_content,
            "exists": translation_path.exists(),
            "size": translation_meta.as_ref().map(|m| m.len()).unwrap_or(0),
            "age_secs": trans_mtime
        },
        "diff": diff_output
    }))
}
