//! Repository trait and related types

use crate::config::RepoConfig;
use crate::repo::{ChangelogEntry, ChangelogKey, PackageInfo};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// 仓库元数据信息
#[derive(Debug, Clone)]
pub struct RepoMetadata {
    /// 仓库 ID
    pub repo_id: String,
    /// 元数据校验和
    pub checksum: String,
    /// 元数据版本
    pub timestamp: u64,
}

/// 元数据文件位置
#[derive(Debug, Clone)]
pub struct MetadataLocation {
    /// 元数据类型
    pub kind: MetadataType,
    /// 相对路径
    pub path: String,
    /// repomd.xml 里登记的校验和，用于判断缓存是否过期
    pub checksum: String,
}

/// 元数据类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataType {
    /// 主元数据 (primary.xml.gz)
    Primary,
    /// 文件列表 (filelists.xml.gz)
    Filelists,
    /// 其他元数据 (other.xml.gz)
    Other,
    /// 压缩包 (comps.xml.gz)
    Comps,
    /// 更新信息 (updateinfo.xml.gz)
    UpdateInfo,
    /// 签名信息
    GPG,
    /// 未知类型
    Unknown,
}

impl MetadataType {
    /// 从字符串创建元数据类型
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "primary" => MetadataType::Primary,
            "filelists" => MetadataType::Filelists,
            "other" => MetadataType::Other,
            "comps" => MetadataType::Comps,
            "updateinfo" => MetadataType::UpdateInfo,
            "gpg" => MetadataType::GPG,
            _ => MetadataType::Unknown,
        }
    }

    /// 获取元数据文件名
    pub fn filename(&self) -> &'static str {
        match self {
            MetadataType::Primary => "primary.xml.gz",
            MetadataType::Filelists => "filelists.xml.gz",
            MetadataType::Other => "other.xml.gz",
            MetadataType::Comps => "comps.xml",
            MetadataType::UpdateInfo => "updateinfo.xml.gz",
            MetadataType::GPG => "pubkey.gpg",
            MetadataType::Unknown => "unknown",
        }
    }
}

/// 仓库 trait
pub trait Repository: Send + Sync {
    /// 获取仓库 ID
    fn id(&self) -> &str;

    /// 获取仓库配置
    fn config(&self) -> &RepoConfig;

    /// 获取元数据
    fn metadata(&self) -> Option<&RepoMetadata>;

    /// 检查仓库是否可用
    fn is_available(&self) -> bool;

    /// 刷新元数据
    fn refresh(&mut self) -> crate::error::Result<()>;

    /// 按需加载元数据（T-21）
    ///
    /// `force` 为真（对应 `--refresh`）时忽略本地缓存重新下载，否则缓存
    /// 没过期就直接用本地的。默认实现没有本地缓存可用，只能重新下载。
    fn load_metadata(&mut self, force: bool) -> crate::error::Result<()> {
        let _ = force;
        self.refresh()
    }

    /// 获取仓库本地缓存路径
    fn cache_path(&self) -> PathBuf;

    /// 获取仓库中的包列表
    fn list_packages(&self) -> Vec<&PackageInfo>;

    /// 找出仓库中包含指定文件路径的包
    ///
    /// 需要 filelists.xml，代价较高（几百 MB 解压量），只在 `provides <path>` 时用。
    fn find_file_providers(&self, _path: &str) -> crate::error::Result<Vec<PackageInfo>> {
        Ok(Vec::new())
    }

    /// 取 `wanted` 里那些包的 changelog（来自 other.xml）
    ///
    /// 只有 `--changelog` 时才需要这份元数据，默认实现按「仓库不提供」处理。
    fn changelogs(
        &self,
        _wanted: &HashSet<ChangelogKey>,
    ) -> crate::error::Result<HashMap<ChangelogKey, Vec<ChangelogEntry>>> {
        Ok(HashMap::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_metadata_type_from_str() {
        assert_eq!(MetadataType::from_str("primary"), MetadataType::Primary);
        assert_eq!(MetadataType::from_str("filelists"), MetadataType::Filelists);
        assert_eq!(MetadataType::from_str("other"), MetadataType::Other);
        assert_eq!(
            MetadataType::from_str("unknown_type"),
            MetadataType::Unknown
        );
    }

    #[test]
    fn test_metadata_type_filename() {
        assert_eq!(MetadataType::Primary.filename(), "primary.xml.gz");
        assert_eq!(MetadataType::Filelists.filename(), "filelists.xml.gz");
        assert_eq!(MetadataType::Comps.filename(), "comps.xml");
    }
}
