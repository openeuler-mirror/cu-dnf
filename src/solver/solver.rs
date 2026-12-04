//! 求解器抽象与实现

use crate::package::{Dependency, Nevra};
use crate::repo::UpdateType as RepoUpdateType;

/// 求解策略
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolverPolicy {
    /// 最佳版本 - 选择最新版本
    Best,
    /// 首次匹配 - 选择第一个满足的
    FirstMatch,
    /// 保留版本 - 尽量保留已安装版本
    KeepInstalled,
}

/// 可求解单元 (Solvable)
#[derive(Debug, Clone)]
pub struct Solvable {
    /// 唯一标识
    pub id: u64,
    /// NEVRA 信息
    pub nevra: Nevra,
    /// 仓库 ID
    pub repo_id: String,
    /// 依赖列表
    pub requires: Vec<Dependency>,
    /// 提供列表
    pub provides: Vec<Dependency>,
    /// 冲突列表
    pub conflicts: Vec<Dependency>,
    /// 废弃列表
    pub obsoletes: Vec<Dependency>,
    /// 建议列表
    pub recommends: Vec<Dependency>,
    /// 建议 (弱)
    pub suggests: Vec<Dependency>,
    /// 补充列表
    pub supplements: Vec<Dependency>,
    /// 增强列表
    pub enhances: Vec<Dependency>,
    /// 是否已安装
    pub installed: bool,
    /// 来源路径 (本地 RPM)
    pub local_path: Option<std::path::PathBuf>,
    /// 仓库中 RPM 的相对路径 (来自 primary.xml <location href="...">)
    /// RPM 包下载大小 (字节)
    pub download_size: u64,
    /// RPM 包安装后大小 (字节)
    pub installed_size: u64,
    /// RPM 在仓库中的相对路径
    pub location: Option<String>,
    /// RPM 包校验和 (来自 primary.xml <checksum>，十六进制字符串)
    pub checksum: Option<String>,
    /// 更新类型 (security/bugfix/enhancement)
    pub update_type: RepoUpdateType,
}

impl Default for Solvable {
    fn default() -> Self {
        Self {
            id: 0,
            nevra: Nevra::default(),
            repo_id: String::new(),
            requires: Vec::new(),
            provides: Vec::new(),
            conflicts: Vec::new(),
            obsoletes: Vec::new(),
            recommends: Vec::new(),
            suggests: Vec::new(),
            supplements: Vec::new(),
            enhances: Vec::new(),
            installed: false,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: RepoUpdateType::default(),
        }
    }
}

impl Solvable {
    /// 检查是否满足依赖要求
    pub fn satisfies(&self, dep: &Dependency) -> bool {
        // 检查 provides 中是否有满足的项
        for provide in &self.provides {
            if provide.satisfies(&dep.name, Some(&self.nevra)) {
                return true;
            }
        }
        false
    }

    /// 获取完整名称
    pub fn full_name(&self) -> String {
        self.nevra.to_string()
    }
}

/// 可求解集合
#[derive(Debug, Clone, Default)]
pub struct SolvableSet {
    /// 所有可求解单元
    solvables: Vec<Solvable>,
    /// 按名称索引
    by_name: std::collections::HashMap<String, Vec<u64>>,
}

impl SolvableSet {
    /// 创建新的可求解集合
    pub fn new() -> Self {
        Self {
            solvables: Vec::new(),
            by_name: std::collections::HashMap::new(),
        }
    }

    /// 添加可求解单元
    pub fn add(&mut self, solvable: Solvable) -> u64 {
        let id = self.solvables.len() as u64;
        self.by_name
            .entry(solvable.nevra.name.clone())
            .or_default()
            .push(id);
        self.solvables.push(solvable);
        id
    }

    /// 根据名称查找
    pub fn find_by_name(&self, name: &str) -> Vec<&Solvable> {
        self.by_name
            .get(name)
            .map(|ids| {
                ids.iter()
                    .filter_map(|&id| self.solvables.get(id as usize))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 查找满足依赖的所有可求解单元
    pub fn find_satisfying(&self, dep: &Dependency) -> Vec<&Solvable> {
        self.solvables.iter().filter(|s| s.satisfies(dep)).collect()
    }

    /// 获取已安装的
    pub fn installed(&self) -> Vec<&Solvable> {
        self.solvables.iter().filter(|s| s.installed).collect()
    }

    /// 获取可用的 (未安装)
    pub fn available(&self) -> Vec<&Solvable> {
        self.solvables.iter().filter(|s| !s.installed).collect()
    }

    /// 获取所有
    pub fn all(&self) -> &[Solvable] {
        &self.solvables
    }

    /// 根据名称和更新类型查找
    pub fn find_by_name_and_update_type(
        &self,
        name: &str,
        update_type: RepoUpdateType,
    ) -> Vec<&Solvable> {
        self.find_by_name(name)
            .into_iter()
            .filter(|s| s.update_type == update_type)
            .collect()
    }

    /// 查找所有指定更新类型的包
    pub fn find_by_update_type(&self, update_type: RepoUpdateType) -> Vec<&Solvable> {
        self.solvables
            .iter()
            .filter(|s| s.update_type == update_type)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{DepFlags, Dependency};
    use crate::repo::UpdateType;

    /// 创建测试用 Solvable
    fn create_test_solvable(name: &str, version: &str, installed: bool) -> Solvable {
        Solvable {
            id: 0,
            nevra: Nevra {
                name: name.to_string(),
                epoch: 0,
                version: version.to_string(),
                release: "1".to_string(),
                arch: "x86_64".to_string(),
            },
            repo_id: "test".to_string(),
            requires: vec![],
            provides: vec![],
            conflicts: vec![],
            obsoletes: vec![],
            recommends: vec![],
            suggests: vec![],
            supplements: vec![],
            enhances: vec![],
            installed,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: UpdateType::default(),
        }
    }

    #[test]
    fn test_solvable_satisfies() {
        // 创建需要 libfoo 的包
        let dep = Dependency {
            name: "libfoo".to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        };

        // 创建提供 libfoo 的包
        let mut provider = create_test_solvable("libfoo-provider", "1.0", false);
        provider.provides.push(Dependency {
            name: "libfoo".to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        });

        assert!(provider.satisfies(&dep));
    }

    #[test]
    fn test_solvable_full_name() {
        let solvable = create_test_solvable("vim", "9.0", true);
        assert_eq!(solvable.full_name(), "vim-9.0-1.x86_64");
    }

    #[test]
    fn test_solvable_set_new() {
        let set = SolvableSet::new();
        assert_eq!(set.all().len(), 0);
    }

    #[test]
    fn test_solvable_set_add() {
        let mut set = SolvableSet::new();
        let solvable = create_test_solvable("test-pkg", "1.0", false);
        let id = set.add(solvable);
        assert_eq!(id, 0);
        assert_eq!(set.all().len(), 1);
    }

    #[test]
    fn test_solvable_set_find_by_name() {
        let mut set = SolvableSet::new();
        set.add(create_test_solvable("vim", "9.0", true));
        set.add(create_test_solvable("vim", "8.0", false));
        set.add(create_test_solvable("bash", "5.0", true));

        let vim_packages = set.find_by_name("vim");
        assert_eq!(vim_packages.len(), 2);

        let bash_packages = set.find_by_name("bash");
        assert_eq!(bash_packages.len(), 1);

        let not_exist = set.find_by_name("nonexistent");
        assert_eq!(not_exist.len(), 0);
    }

    #[test]
    fn test_solvable_set_installed() {
        let mut set = SolvableSet::new();
        set.add(create_test_solvable("pkg1", "1.0", true));
        set.add(create_test_solvable("pkg2", "1.0", false));
        set.add(create_test_solvable("pkg3", "1.0", true));

        let installed = set.installed();
        assert_eq!(installed.len(), 2);
    }

    #[test]
    fn test_solvable_set_available() {
        let mut set = SolvableSet::new();
        set.add(create_test_solvable("pkg1", "1.0", true));
        set.add(create_test_solvable("pkg2", "1.0", false));
        set.add(create_test_solvable("pkg3", "1.0", false));

        let available = set.available();
        assert_eq!(available.len(), 2);
    }

    #[test]
    fn test_solvable_set_find_satisfying() {
        let mut set = SolvableSet::new();

        // 添加一个提供 libfoo 的包
        let mut provider = create_test_solvable("libfoo", "1.0", false);
        provider.provides.push(Dependency {
            name: "libfoo".to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        });
        set.add(provider);

        let dep = Dependency {
            name: "libfoo".to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        };

        let satisfying = set.find_satisfying(&dep);
        assert_eq!(satisfying.len(), 1);
        assert_eq!(satisfying[0].nevra.name, "libfoo");
    }
}
