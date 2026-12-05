//! Download action implementation
//!
//! This module implements the `dnf download` command functionality.

use crate::error::Result;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use reqwest::blocking::Client;

/// 下载项
#[derive(Debug, Clone)]
pub struct DownloadItem {
    /// 包名
    pub package_name: String,
    /// 完整下载 URL
    pub url: String,
    /// 目标文件路径
    pub dest_path: PathBuf,
    /// 包大小 (字节)
    pub size: u64,
    /// 校验和
    pub checksum: Option<String>,
}

/// 下载选项
#[derive(Debug, Clone)]
pub struct DownloadOptions {
    /// 是否解析依赖
    pub resolve: bool,
    /// 是否下载源码 RPM
    pub source: bool,
    /// 目标目录
    pub destdir: PathBuf,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            resolve: false,
            source: false,
            destdir: PathBuf::from("."),
        }
    }
}

/// 已下载的文件信息
#[derive(Debug, Clone)]
pub struct DownloadedFile {
    /// 包名
    pub package_name: String,
    /// 文件路径
    pub file_path: PathBuf,
    /// 文件大小
    pub size: u64,
}

/// 下载结果
#[derive(Debug, Clone)]
pub struct DownloadResult {
    /// 成功数
    pub success_count: usize,
    /// 失败数
    pub failed_count: usize,
    /// 已下载文件列表
    pub downloaded: Vec<DownloadedFile>,
    /// 失败列表 (包名, 错误信息)
    pub failed: Vec<(String, String)>,
}

impl DownloadResult {
    /// 摘要
    pub fn summary(&self) -> String {
        let mut lines = Vec::new();

        if !self.downloaded.is_empty() {
            lines.push("Downloaded packages:".to_string());
            for f in &self.downloaded {
                let size_str = format_size(f.size);
                lines.push(format!(
                    "  {} - {} ({})",
                    f.package_name,
                    f.file_path.display(),
                    size_str
                ));
            }
        }

        if !self.failed.is_empty() {
            lines.push("\nFailed packages:".to_string());
            for (name, error) in &self.failed {
                lines.push(format!("  {}: {}", name, error));
            }
        }

        lines.push(format!(
            "\nDownload Summary:\n  Success: {}\n  Failed:  {}",
            self.success_count, self.failed_count
        ));

        lines.join("\n")
    }
}

/// 下载动作
pub struct DownloadAction {
    options: DownloadOptions,
}

impl DownloadAction {
    /// 创建新的下载动作
    pub fn new(options: DownloadOptions) -> Self {
        Self { options }
    }

    /// 执行下载
    pub fn execute(&self, items: &[DownloadItem]) -> Result<DownloadResult> {
        // 确保目标目录存在
        fs::create_dir_all(&self.options.destdir)?;

        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(300))
            .build()?;

        let mut downloaded = Vec::new();
        let mut failed = Vec::new();

        for item in items {
            match self.download_one(&client, item) {
                Ok(file_path) => {
                    let file_size = fs::metadata(&file_path)
                        .map(|m| m.len())
                        .unwrap_or(0);
                    downloaded.push(DownloadedFile {
                        package_name: item.package_name.clone(),
                        file_path,
                        size: file_size,
                    });
                }
                Err(e) => {
                    tracing::warn!("Failed to download {}: {}", item.package_name, e);
                    failed.push((item.package_name.clone(), e.to_string()));
                }
            }
        }

        Ok(DownloadResult {
            success_count: downloaded.len(),
            failed_count: failed.len(),
            downloaded,
            failed,
        })
    }

    /// 下载单个包
    fn download_one(&self, client: &Client, item: &DownloadItem) -> Result<PathBuf> {
        tracing::info!("Downloading {} from {}", item.package_name, item.url);

        let response = client.get(&item.url).send()?.error_for_status()?;
        let content = response.bytes()?;

        let mut file = fs::File::create(&item.dest_path)?;
        file.write_all(&content)?;
        drop(file);

        // 写盘完成后校验摘要，失败则删除文件并计入失败列表
        if let Err(e) =
            crate::package::verify_file_checksum(&item.dest_path, item.checksum.as_deref())
        {
            let _ = fs::remove_file(&item.dest_path);
            return Err(e);
        }

        tracing::info!(
            "Downloaded {} to {}",
            item.package_name,
            item.dest_path.display()
        );

        Ok(item.dest_path.clone())
    }
}

/// 格式化文件大小
pub fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;

    if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.2} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_download_options_default() {
        let options = DownloadOptions::default();
        assert!(!options.resolve);
        assert!(!options.source);
        assert_eq!(options.destdir, PathBuf::from("."));
    }

    #[test]
    fn test_format_size() {
        assert_eq!(format_size(500), "500 B");
        assert_eq!(format_size(1024), "1.00 KB");
        assert_eq!(format_size(1024 * 1024), "1.00 MB");
        assert_eq!(format_size(1024 * 1024 * 1024), "1.00 GB");
    }

    #[test]
    fn test_download_result_summary() {
        let mut downloaded = Vec::new();
        downloaded.push(DownloadedFile {
            package_name: "vim".to_string(),
            file_path: PathBuf::from("/tmp/vim.rpm"),
            size: 1024,
        });

        let result = DownloadResult {
            success_count: 1,
            failed_count: 0,
            downloaded,
            failed: vec![],
        };

        let summary = result.summary();
        assert!(summary.contains("vim"));
        assert!(summary.contains("Success: 1"));
    }

    #[test]
    fn test_download_result_with_failures() {
        let result = DownloadResult {
            success_count: 0,
            failed_count: 1,
            downloaded: vec![],
            failed: vec![("bash".to_string(), "404 Not Found".to_string())],
        };

        let summary = result.summary();
        assert!(summary.contains("bash"));
        assert!(summary.contains("404"));
        assert!(summary.contains("Failed:  1"));
    }
}
