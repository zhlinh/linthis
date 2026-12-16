// Copyright 2024 zhlinh and linthis Project Authors. All rights reserved.
// Use of this source code is governed by a MIT-style
// license that can be found at
//
// https://opensource.org/license/MIT
//
// The above copyright notice and this permission
// notice shall be included in all copies or
// substantial portions of the Software.

//! Plugin fetcher for cloning and updating Git repositories.
//!
//! Uses shell Git commands via std::process::Command to:
//! - Clone plugin repositories with shallow clone (--depth 1)
//! - Update existing cached plugins (git pull)
//! - Checkout specific refs (tags, branches, commits)

use chrono::Utc;
use std::path::Path;
use std::process::Command;

use super::cache::{CachedPlugin, PluginCache};
use super::{log_plugin_operation, sanitize_git_url, PluginError, PluginSource, Result};

/// Plugin fetcher handles Git operations
#[derive(Debug)]
pub struct PluginFetcher {
    verbose: bool,
}

impl Default for PluginFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginFetcher {
    /// Create a new plugin fetcher
    pub fn new() -> Self {
        Self { verbose: false }
    }

    /// Create a fetcher with verbose logging
    pub fn with_verbose(verbose: bool) -> Self {
        Self { verbose }
    }

    /// Check if Git is available on the system
    pub fn check_git_available() -> Result<()> {
        let output = Command::new("git").arg("--version").output();

        match output {
            Ok(output) if output.status.success() => Ok(()),
            _ => Err(PluginError::GitNotInstalled),
        }
    }

    /// Fetch a plugin from Git repository or use local path
    ///
    /// If already cached, returns the cached version unless force_update is true.
    /// For local paths, directly uses the path without cloning.
    pub fn fetch(
        &self,
        source: &PluginSource,
        cache: &PluginCache,
        force_update: bool,
    ) -> Result<CachedPlugin> {
        let raw_url = source
            .url
            .as_ref()
            .ok_or_else(|| PluginError::CloneFailed {
                url: source.name.clone(),
                message: "No URL provided for plugin".to_string(),
            })?;

        // The stored/resolved URL may be polluted by an upstream shell wrapper
        // that prints log lines to stdout before the real URL (e.g. a corporate
        // git proxy emitting `[INFO] SSH 认证成功...`). Recover the clean URL so
        // the cache path and git clone are not corrupted.
        let url_owned = sanitize_git_url(raw_url);
        if url_owned != *raw_url {
            log_plugin_operation(
                "sanitize",
                &format!("recovered plugin URL from polluted input: {url_owned}"),
                self.verbose,
            );
        }
        let url = url_owned.as_str();

        // Check if this is a local path (based on the sanitized URL)
        if is_local_path(url) {
            return self.fetch_local(source, url);
        }

        // Check Git availability first (only needed for remote URLs)
        Self::check_git_available()?;

        let cache_path = cache.fetch_path_for_url(url, force_update);
        let was_cached = cache_path.exists();

        // Check if already cached
        if cache_path.exists() {
            if force_update {
                log_plugin_operation("update", &format!("Updating {}", source.name), self.verbose);
                self.update_plugin(url, &cache_path, source.git_ref.as_deref())?;
            } else {
                log_plugin_operation(
                    "cache hit",
                    &format!("Using cached {}", source.name),
                    self.verbose,
                );
            }
        } else {
            log_plugin_operation("clone", &format!("Cloning {}", url), self.verbose);
            self.clone_plugin(url, &cache_path, source.git_ref.as_deref())?;
        }

        // Get current commit hash
        let commit_hash = self.get_local_commit_hash(&cache_path);

        // Create/update cache metadata
        let now = Utc::now();
        let plugin = CachedPlugin {
            name: source.name.clone(),
            url: url.to_string(),
            git_ref: source.git_ref.clone(),
            commit_hash,
            cached_at: now,
            last_updated: now,
            cache_path,
        };

        // A normal cache hit only reads the plugin. Refreshing metadata here
        // used to make loading a readable global plugin require write access.
        if Self::should_save_metadata(was_cached, force_update) {
            cache.save_cache_metadata(&plugin)?;
        }

        Ok(plugin)
    }

    fn should_save_metadata(was_cached: bool, force_update: bool) -> bool {
        !was_cached || force_update
    }

    /// Fetch a plugin from a local path (no cloning needed)
    fn fetch_local(&self, source: &PluginSource, path: &str) -> Result<CachedPlugin> {
        // Resolve the path (handle relative paths)
        let local_path = std::path::PathBuf::from(path);
        let resolved_path = if local_path.is_relative() {
            std::env::current_dir()
                .map_err(|e| PluginError::CacheError {
                    message: format!("Failed to get current directory: {}", e),
                })?
                .join(&local_path)
        } else {
            local_path
        };

        // Canonicalize to get absolute path
        let canonical_path =
            std::fs::canonicalize(&resolved_path).map_err(|e| PluginError::CacheError {
                message: format!("Local plugin path '{}' not found: {}", path, e),
            })?;

        // Check if manifest exists
        let manifest_path = canonical_path.join("linthis-plugin.toml");
        if !manifest_path.exists() {
            return Err(PluginError::InvalidManifest {
                path: manifest_path,
                message: "linthis-plugin.toml not found in local plugin directory".to_string(),
            });
        }

        log_plugin_operation(
            "local",
            &format!("Using local plugin at {}", canonical_path.display()),
            self.verbose,
        );

        // Get commit hash if it's a git repo
        let commit_hash = self.get_local_commit_hash(&canonical_path);

        let now = Utc::now();
        Ok(CachedPlugin {
            name: source.name.clone(),
            url: path.to_string(),
            git_ref: source.git_ref.clone(),
            commit_hash,
            cached_at: now,
            last_updated: now,
            cache_path: canonical_path,
        })
    }

    /// Clone a plugin repository with shallow clone
    pub fn clone_plugin(&self, url: &str, target_path: &Path, git_ref: Option<&str>) -> Result<()> {
        // Ensure parent directory exists
        if let Some(parent) = target_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Build clone command
        let mut cmd = Command::new("git");
        cmd.arg("clone")
            .arg("--depth")
            .arg("1")
            .arg("--single-branch");

        // Add branch if specified
        if let Some(ref_name) = git_ref {
            cmd.arg("--branch").arg(ref_name);
        }

        cmd.arg(url).arg(target_path);

        log_plugin_operation(
            "git",
            &format!("git clone --depth 1 {} {:?}", url, target_path),
            self.verbose,
        );

        let output = cmd.output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);

            // If HTTPS fails, try SSH fallback
            if url.starts_with("https://") {
                let ssh_url = https_to_ssh_url(url);
                log_plugin_operation(
                    "git",
                    &format!("HTTPS clone failed, trying SSH: {}", ssh_url),
                    true,
                );
                // Clean up failed clone attempt
                let _ = std::fs::remove_dir_all(target_path);
                match self.clone_plugin(&ssh_url, target_path, git_ref) {
                    Ok(()) => return Ok(()),
                    Err(_ssh_err) => {
                        // Both failed — report both URLs
                        return Err(PluginError::CloneFailed {
                            url: url.to_string(),
                            message: format!(
                                "HTTPS failed: {}\nSSH ({}) also failed: {}",
                                stderr.trim(),
                                ssh_url,
                                _ssh_err
                            ),
                        });
                    }
                }
            }

            return Err(PluginError::CloneFailed {
                url: url.to_string(),
                message: stderr.to_string(),
            });
        }

        // If git_ref is a commit hash, we need to fetch and checkout it
        if let Some(ref_name) = git_ref {
            if self.looks_like_commit_hash(ref_name) {
                self.checkout_commit(target_path, ref_name)?;
            }
        }

        Ok(())
    }

    /// Update an existing cached plugin
    pub fn update_plugin(&self, url: &str, cache_path: &Path, git_ref: Option<&str>) -> Result<()> {
        // Fetch latest changes
        let mut cmd = Command::new("git");
        cmd.current_dir(cache_path)
            .arg("fetch")
            .arg("--depth")
            .arg("1");

        if let Some(ref_name) = git_ref {
            cmd.arg("origin").arg(ref_name);
        }

        log_plugin_operation("git", "git fetch --depth 1", self.verbose);

        let output = cmd.output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PluginError::UpdateFailed {
                name: url.to_string(),
                message: stderr.to_string(),
            });
        }

        // Reset to origin/HEAD or specified ref
        let mut reset_cmd = Command::new("git");
        reset_cmd.current_dir(cache_path).arg("reset").arg("--hard");

        if let Some(ref_name) = git_ref {
            if self.looks_like_commit_hash(ref_name) {
                reset_cmd.arg(ref_name);
            } else {
                reset_cmd.arg(format!("origin/{}", ref_name));
            }
        } else {
            reset_cmd.arg("origin/HEAD");
        }

        log_plugin_operation("git", "git reset --hard", self.verbose);

        let reset_output = reset_cmd.output()?;

        if !reset_output.status.success() {
            let stderr = String::from_utf8_lossy(&reset_output.stderr);
            return Err(PluginError::UpdateFailed {
                name: url.to_string(),
                message: stderr.to_string(),
            });
        }

        Ok(())
    }

    /// Checkout a specific commit (for commit hash refs)
    fn checkout_commit(&self, repo_path: &Path, commit: &str) -> Result<()> {
        // Fetch the specific commit
        let fetch_output = Command::new("git")
            .current_dir(repo_path)
            .arg("fetch")
            .arg("--depth")
            .arg("1")
            .arg("origin")
            .arg(commit)
            .output()?;

        if !fetch_output.status.success() {
            // Commit might already be fetched, continue
            log_plugin_operation(
                "git",
                "Commit fetch failed, trying checkout anyway",
                self.verbose,
            );
        }

        // Checkout the commit
        let checkout_output = Command::new("git")
            .current_dir(repo_path)
            .arg("checkout")
            .arg(commit)
            .output()?;

        if !checkout_output.status.success() {
            let stderr = String::from_utf8_lossy(&checkout_output.stderr);
            return Err(PluginError::CloneFailed {
                url: commit.to_string(),
                message: format!("Failed to checkout commit: {}", stderr),
            });
        }

        Ok(())
    }

    /// Check if a string looks like a Git commit hash
    fn looks_like_commit_hash(&self, s: &str) -> bool {
        s.len() >= 7 && s.len() <= 40 && s.chars().all(|c| c.is_ascii_hexdigit())
    }

    /// Check if we're likely offline (network unavailable)
    pub fn check_network_available(&self, url: &str) -> bool {
        // Try a quick git ls-remote to check connectivity
        let output = Command::new("git")
            .arg("ls-remote")
            .arg("--exit-code")
            .arg("--heads")
            .arg(url)
            .arg("HEAD")
            .output();

        match output {
            Ok(output) => output.status.success(),
            Err(_) => false,
        }
    }

    /// Get the current local commit hash from a cached repository
    pub fn get_local_commit_hash(&self, cache_path: &Path) -> Option<String> {
        let output = Command::new("git")
            .current_dir(cache_path)
            .arg("rev-parse")
            .arg("HEAD")
            .output()
            .ok()?;

        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            return extract_commit_hash(&stdout);
        }
        None
    }

    /// Check if a cached plugin has updates available
    ///
    /// Returns true if the remote has a different commit hash than local
    pub fn has_updates(&self, cache_path: &Path, url: &str, git_ref: Option<&str>) -> bool {
        // If not cached, can't check for updates
        if !cache_path.exists() {
            return false;
        }

        let local_hash = match self.get_local_commit_hash(cache_path) {
            Some(hash) => hash,
            None => return false,
        };

        let remote_hash = match self.get_remote_commit_hash(url, git_ref) {
            Some(hash) => hash,
            None => return false,
        };

        local_hash != remote_hash
    }

    /// Get the remote HEAD commit hash for a repository
    pub fn get_remote_commit_hash(&self, url: &str, git_ref: Option<&str>) -> Option<String> {
        let ref_name = git_ref.unwrap_or("HEAD");

        let output = Command::new("git")
            .arg("ls-remote")
            .arg(url)
            .arg(ref_name)
            .output()
            .ok()?;

        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // Format: "hash\trefs/heads/branch" or "hash\tHEAD"
            return extract_commit_hash(&stdout);
        }
        None
    }

    /// Check if a cached plugin has updates available
    pub fn check_for_updates(
        &self,
        source: &PluginSource,
        cache: &PluginCache,
    ) -> Option<(String, String)> {
        let url = source.url.as_ref()?;
        let cache_path = cache.url_to_cache_path(url);

        if !cache_path.exists() {
            return None;
        }

        let local_hash = self.get_local_commit_hash(&cache_path)?;
        let remote_hash = self.get_remote_commit_hash(url, source.git_ref.as_deref())?;

        if local_hash != remote_hash {
            Some((local_hash, remote_hash))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_looks_like_commit_hash() {
        let fetcher = PluginFetcher::new();

        assert!(fetcher.looks_like_commit_hash("abc1234"));
        assert!(fetcher.looks_like_commit_hash("abc1234567890abcdef1234567890abcdef1234")); // 40 chars
        assert!(!fetcher.looks_like_commit_hash("main"));
        assert!(!fetcher.looks_like_commit_hash("v1.0.0"));
        assert!(!fetcher.looks_like_commit_hash("abc")); // too short
    }

    #[test]
    fn test_git_available() {
        // This test will pass if git is installed, skip otherwise
        let result = PluginFetcher::check_git_available();
        // Just check it doesn't panic; availability depends on system
        let _ = result;
    }

    #[test]
    fn test_https_to_ssh_url() {
        assert_eq!(
            super::https_to_ssh_url("https://github.com/user/repo.git"),
            "git@github.com:user/repo.git"
        );
        assert_eq!(
            super::https_to_ssh_url("https://gitlab.example.com/team/config.git"),
            "git@gitlab.example.com:team/config.git"
        );
        // Non-HTTPS URL returned as-is
        assert_eq!(
            super::https_to_ssh_url("git@github.com:user/repo.git"),
            "git@github.com:user/repo.git"
        );
    }

    #[test]
    fn extract_commit_hash_from_clean_ls_remote() {
        let out = "1234567890abcdef1234567890abcdef12345678\tHEAD";
        assert_eq!(
            super::extract_commit_hash(out),
            Some("1234567890abcdef1234567890abcdef12345678".to_string())
        );
    }

    #[test]
    fn extract_commit_hash_skips_wrapper_log_noise() {
        // A wrapped git prints an [INFO] line to stdout before the real output.
        let out = "[INFO] SSH 认证成功，使用 SSH 拉取插件\n\
                   1234567890abcdef1234567890abcdef12345678\trefs/heads/main";
        assert_eq!(
            super::extract_commit_hash(out),
            Some("1234567890abcdef1234567890abcdef12345678".to_string())
        );
    }

    #[test]
    fn extract_commit_hash_none_when_no_hash() {
        assert_eq!(
            super::extract_commit_hash("[INFO] auth ok\nfatal: nope"),
            None
        );
        assert_eq!(super::extract_commit_hash(""), None);
    }
}

/// Whether a URL string refers to a local filesystem path.
fn is_local_path(url: &str) -> bool {
    url.starts_with('/') || url.starts_with("./") || url.starts_with("../")
}

/// Extract the first Git commit hash from command output.
///
/// A wrapped `git` (e.g. a corporate proxy) may print log lines such as
/// `[INFO] SSH 认证成功...` to stdout alongside the real output, so scan all
/// whitespace-delimited tokens for the first hex hash rather than assuming the
/// first token is the hash. Returns the first hex token of length >= 7.
fn extract_commit_hash(stdout: &str) -> Option<String> {
    stdout
        .split_whitespace()
        .find(|tok| tok.len() >= 7 && tok.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|hash| hash.to_string())
}

/// Convert an HTTPS git URL to SSH format.
/// `https://github.com/user/repo.git` → `git@github.com:user/repo.git`
fn https_to_ssh_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("https://") {
        if let Some(slash_pos) = rest.find('/') {
            let host = &rest[..slash_pos];
            let path = &rest[slash_pos + 1..];
            return format!("git@{}:{}", host, path);
        }
    }
    url.to_string()
}
