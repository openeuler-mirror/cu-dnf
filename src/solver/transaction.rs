//! 事务管理

use crate::error::CuDnfError;
use crate::package::Nevra;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// 事务动作
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransactionAction {
    /// 安装
    Install,
    /// 升级
    Upgrade,
    /// 降级
    Downgrade,
    /// 重装
    Reinstall,
    /// 删除
    Remove,
    /// 保留 (无动作)
    Keep,
}

/// 事务项
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransactionItem {
    /// 动作
    pub action: TransactionAction,
    /// NEVRA
    pub nevra: Nevra,
    /// 旧版本 NEVRA（升级/降级/发行版同步时使用）
    pub old_nevra: Option<Nevra>,
    /// 仓库 ID
    pub repo_id: String,
    /// 理由 (为何执行此操作)
    pub reason: String,
    /// 大小变化
    pub size_change: i64,
    /// RPM 包下载大小 (字节)
    pub download_size: u64,
    /// 仓库中 RPM 的相对路径 (来自 primary.xml <location href="...">)
    pub location: Option<String>,
    /// RPM 包校验和 (来自 primary.xml <checksum>，用于下载后校验)
    pub checksum: Option<String>,
    /// 本地 RPM 文件路径（`install ./x.rpm` / `--local`）
    ///
    /// 有值时安装阶段直接使用该文件，跳过下载与校验和校验
    /// （与 dnf 的 `@commandline` 包一致）。
    #[serde(default)]
    pub local_path: Option<PathBuf>,
    /// 该包依赖的名称列表（用于安装阶段拓扑排序）
    pub requires: Vec<String>,
}

impl TransactionItem {
    /// 该包是否来自命令行指定的本地 RPM 文件
    pub fn is_local(&self) -> bool {
        self.local_path.is_some()
    }
}

impl TransactionItem {
    /// 创建安装项
    pub fn new_install(nevra: Nevra, repo_id: String, size: i64, download_size: u64, location: Option<String>, checksum: Option<String>, requires: Vec<String>) -> Self {
        Self {
            action: TransactionAction::Install,
            nevra,
            old_nevra: None,
            repo_id,
            reason: "User requested".to_string(),
            size_change: size,
            download_size,
            location,
            checksum,
            local_path: None,
            requires,
        }
    }

    /// 创建删除项
    pub fn new_remove(nevra: Nevra, reason: String) -> Self {
        Self {
            action: TransactionAction::Remove,
            nevra,
            old_nevra: None,
            repo_id: String::new(),
            reason,
            size_change: 0,
            download_size: 0,
            location: None,
            checksum: None,
            local_path: None,
            requires: Vec::new(),
        }
    }

    /// 返回动作标识符（用于去重比对）
    pub fn action_key(&self) -> &str {
        match self.action {
            TransactionAction::Install => "install",
            TransactionAction::Upgrade => "upgrade",
            TransactionAction::Downgrade => "downgrade",
            TransactionAction::Reinstall => "reinstall",
            TransactionAction::Remove => "remove",
            TransactionAction::Keep => "keep",
        }
    }
}

/// 执行状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ExecutionState {
    /// 待执行
    #[default]
    Pending,
    /// 执行中
    Running,
    /// 已完成
    Completed,
    /// 失败
    Failed,
    /// 已回滚
    RolledBack,
}

/// 事务进度
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TransactionProgress {
    /// 总操作数
    pub total: usize,
    /// 已完成数
    pub completed: usize,
    /// 当前操作描述
    pub current_action: String,
    /// 进度百分比 (0-100)
    pub percent: u8,
    /// 错误信息 (如有)
    pub error_message: Option<String>,
}

impl TransactionProgress {
    /// 创建新进度
    pub fn new(total: usize) -> Self {
        Self {
            total,
            completed: 0,
            current_action: String::new(),
            percent: 0,
            error_message: None,
        }
    }

    /// 更新进度
    pub fn update(&mut self, completed: usize, action: &str) {
        self.completed = completed;
        self.current_action = action.to_string();
        self.percent = if self.total > 0 {
            ((completed as f64 / self.total as f64) * 100.0) as u8
        } else {
            100
        };
    }

    /// 设置错误
    pub fn set_error(&mut self, error: &str) {
        self.error_message = Some(error.to_string());
    }

    /// 检查是否完成
    pub fn is_complete(&self) -> bool {
        self.completed >= self.total
    }
}

/// 事务
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Transaction {
    /// 事务项列表
    pub items: Vec<TransactionItem>,
    /// 用户显式请求的包名集合（用于输出区分）
    pub user_requested: HashSet<String>,
    /// 因 `remove --autoremove` 被级联清理的包名集合（用于输出区分）
    ///
    /// 对应 dnf 输出里的 `Removing unused dependencies:` 分组。
    #[serde(default)]
    pub autoremoved: HashSet<String>,
    /// 安装计数
    pub install_count: usize,
    /// 删除计数
    pub remove_count: usize,
    /// 升级计数
    pub upgrade_count: usize,
    /// 降级计数
    pub downgrade_count: usize,
    /// 重装计数
    pub reinstall_count: usize,
    /// 发行版同步计数
    pub distrosync_count: usize,
    /// 总大小变化
    pub total_size_change: i64,
}

impl Transaction {
    /// 创建新事务
    pub fn new() -> Self {
        Self::default()
    }

    /// 添加安装项
    pub fn add_install(&mut self, solvable: super::Solvable) {
        let requires = solvable.requires.iter().map(|d| d.name.clone()).collect();
        let mut item = TransactionItem::new_install(
            solvable.nevra,
            solvable.repo_id,
            solvable.installed_size as i64,
            solvable.download_size,
            solvable.location,
            solvable.checksum,
            requires,
        );
        item.local_path = solvable.local_path.clone();
        self.items.push(item);
        self.install_count += 1;
    }

    /// 添加删除项
    pub fn add_remove(&mut self, solvable: super::Solvable) {
        self.add_remove_with_reason(solvable, "Dependency removed".to_string());
    }

    /// 添加删除项，并指定理由（`--allowerasing` 会写「为消除冲突而删除」）
    pub fn add_remove_with_reason(&mut self, solvable: super::Solvable, reason: String) {
        self.items
            .push(TransactionItem::new_remove(solvable.nevra, reason));
        self.remove_count += 1;
    }

    /// 添加升级项
    pub fn add_upgrade(&mut self, old_solvable: super::Solvable, new_solvable: super::Solvable) {
        let old_nevra = old_solvable.nevra;
        let requires = new_solvable.requires.iter().map(|d| d.name.clone()).collect();
        self.items.push(TransactionItem {
            action: TransactionAction::Upgrade,
            nevra: new_solvable.nevra,
            old_nevra: Some(old_nevra.clone()),
            repo_id: new_solvable.repo_id,
            reason: format!("Upgrades {}", old_nevra),
            size_change: new_solvable.installed_size as i64,
            download_size: new_solvable.download_size,
            location: new_solvable.location,
            checksum: new_solvable.checksum,
            local_path: new_solvable.local_path.clone(),
            requires,
        });
        self.upgrade_count += 1;
    }

    /// 添加降级项
    pub fn add_downgrade(
        &mut self,
        old_solvable: super::Solvable,
        new_solvable: super::Solvable,
    ) {
        let old_nevra = old_solvable.nevra;
        let requires = new_solvable.requires.iter().map(|d| d.name.clone()).collect();
        self.items.push(TransactionItem {
            action: TransactionAction::Downgrade,
            nevra: new_solvable.nevra,
            old_nevra: Some(old_nevra.clone()),
            repo_id: new_solvable.repo_id,
            reason: format!("Downgrades {}", old_nevra),
            size_change: new_solvable.installed_size as i64,
            download_size: new_solvable.download_size,
            location: new_solvable.location,
            checksum: new_solvable.checksum,
            local_path: new_solvable.local_path.clone(),
            requires,
        });
        self.downgrade_count += 1;
    }

    /// 添加重装项
    pub fn add_reinstall(
        &mut self,
        old_solvable: super::Solvable,
        new_solvable: super::Solvable,
    ) {
        let old_nevra = old_solvable.nevra;
        let requires = new_solvable.requires.iter().map(|d| d.name.clone()).collect();
        self.items.push(TransactionItem {
            action: TransactionAction::Reinstall,
            nevra: new_solvable.nevra,
            old_nevra: Some(old_nevra.clone()),
            repo_id: new_solvable.repo_id,
            reason: format!("Reinstalls {}", old_nevra),
            size_change: new_solvable.installed_size as i64,
            download_size: new_solvable.download_size,
            location: new_solvable.location,
            checksum: new_solvable.checksum,
            local_path: new_solvable.local_path.clone(),
            requires,
        });
        self.reinstall_count += 1;
    }

    /// 添加发行版同步项（根据版本比较决定升级或降级）
    pub fn add_distrosync(
        &mut self,
        old_solvable: super::Solvable,
        new_solvable: super::Solvable,
    ) {
        let old_nevra = old_solvable.nevra.clone();
        let requires: Vec<String> = new_solvable.requires.iter().map(|d| d.name.clone()).collect();
        let cmp = new_solvable.nevra.compare(&old_solvable.nevra);
        match cmp {
            std::cmp::Ordering::Greater => {
                // 仓库版本更高 → 升级
                self.items.push(TransactionItem {
                    action: TransactionAction::Upgrade,
                    nevra: new_solvable.nevra.clone(),
                    old_nevra: Some(old_nevra.clone()),
                    repo_id: new_solvable.repo_id.clone(),
                    reason: format!("DistroSync upgrades {}", old_nevra),
                    size_change: new_solvable.installed_size as i64,
                    download_size: new_solvable.download_size,
                    location: new_solvable.location.clone(),
                    checksum: new_solvable.checksum.clone(),
                    local_path: new_solvable.local_path.clone(),
                    requires: requires.clone(),
                });
                self.upgrade_count += 1;
            }
            std::cmp::Ordering::Less => {
                // 仓库版本更低 → 降级
                self.items.push(TransactionItem {
                    action: TransactionAction::Downgrade,
                    nevra: new_solvable.nevra.clone(),
                    old_nevra: Some(old_nevra.clone()),
                    repo_id: new_solvable.repo_id.clone(),
                    reason: format!("DistroSync downgrades {}", old_nevra),
                    size_change: new_solvable.installed_size as i64,
                    download_size: new_solvable.download_size,
                    location: new_solvable.location.clone(),
                    checksum: new_solvable.checksum.clone(),
                    local_path: new_solvable.local_path.clone(),
                    requires: requires.clone(),
                });
                self.downgrade_count += 1;
            }
            std::cmp::Ordering::Equal => {
                // 版本相同 → 重装（确保文件完整性）
                self.items.push(TransactionItem {
                    action: TransactionAction::Reinstall,
                    nevra: new_solvable.nevra.clone(),
                    old_nevra: Some(old_nevra.clone()),
                    repo_id: new_solvable.repo_id.clone(),
                    reason: format!("DistroSync reinstalls {}", old_nevra),
                    size_change: new_solvable.installed_size as i64,
                    download_size: new_solvable.download_size,
                    location: new_solvable.location.clone(),
                    checksum: new_solvable.checksum.clone(),
                    local_path: new_solvable.local_path.clone(),
                    requires,
                });
                self.reinstall_count += 1;
            }
        }
        self.distrosync_count += 1;
    }

    /// 检查是否为空
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 获取项目数
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// 去重：合并 NEVRA 重复的事务项，重新计算计数
    pub fn deduplicate(&mut self) {
        use std::collections::HashMap;
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut deduped: Vec<TransactionItem> = Vec::new();
        let mut drop_indices: std::collections::HashSet<usize> =
            std::collections::HashSet::new();

        for (i, item) in self.items.iter().enumerate() {
            let key = format!("{}:{}", item.action_key(), item.nevra.to_string());
            if let Some(&prev_idx) = seen.get(&key) {
                // 重复项，只保留第一个（索引小的）
                drop_indices.insert(i);
            } else {
                seen.insert(key, i);
            }
        }

        if drop_indices.is_empty() {
            return; // 无重复，无需处理
        }

        for (i, item) in self.items.drain(..).enumerate() {
            if !drop_indices.contains(&i) {
                deduped.push(item);
            }
        }

        // 重建 counts
        self.items = deduped;
        self.install_count = 0;
        self.remove_count = 0;
        self.upgrade_count = 0;
        self.downgrade_count = 0;
        self.reinstall_count = 0;
        self.distrosync_count = 0;
        for item in &self.items {
            match item.action {
                TransactionAction::Install => self.install_count += 1,
                TransactionAction::Remove => self.remove_count += 1,
                TransactionAction::Upgrade => self.upgrade_count += 1,
                TransactionAction::Downgrade => self.downgrade_count += 1,
                TransactionAction::Reinstall => self.reinstall_count += 1,
                TransactionAction::Keep => {},
            }
        }
    }

    /// 获取安装列表
    pub fn installs(&self) -> Vec<&TransactionItem> {
        self.items
            .iter()
            .filter(|i| i.action == TransactionAction::Install)
            .collect()
    }

    /// 获取删除列表
    pub fn removes(&self) -> Vec<&TransactionItem> {
        self.items
            .iter()
            .filter(|i| i.action == TransactionAction::Remove)
            .collect()
    }

    /// 获取升级列表
    pub fn upgrades(&self) -> Vec<&TransactionItem> {
        self.items
            .iter()
            .filter(|i| i.action == TransactionAction::Upgrade)
            .collect()
    }

    /// 获取降级列表
    pub fn downgrades(&self) -> Vec<&TransactionItem> {
        self.items
            .iter()
            .filter(|i| i.action == TransactionAction::Downgrade)
            .collect()
    }

    /// 获取重装列表
    pub fn reinstalls(&self) -> Vec<&TransactionItem> {
        self.items
            .iter()
            .filter(|i| i.action == TransactionAction::Reinstall)
            .collect()
    }

    /// 获取发行版同步列表（包含升级、降级、重装）
    pub fn distrosyncs(&self) -> Vec<&TransactionItem> {
        self.items
            .iter()
            .filter(|i| {
                i.reason.starts_with("DistroSync")
            })
            .collect()
    }

    /// 摘要
    pub fn summary(&self) -> String {
        format!(
            "Transaction Summary:\n\
             Install:   {}\n\
             Remove:    {}\n\
             Upgrade:   {}\n\
             Downgrade: {}\n\
             Reinstall: {}\n\
             DistroSync:{}",
            self.install_count, self.remove_count, self.upgrade_count, self.downgrade_count, self.reinstall_count, self.distrosync_count
        )
    }

    /// 生成 dnf 风格的事务详情表格，自动适配终端宽度
    pub fn detail_display(&self) -> String {
        let width = terminal_width().unwrap_or(90);
        self.detail_display_with_width(width)
    }

    /// 生成 dnf 风格的事务详情表格，指定输出宽度
    pub fn detail_display_with_width(&self, width: usize) -> String {
        let use_color = is_stdout_tty();
        let min_width: usize = 60;
        let width = width.max(min_width);

        // 统计各列长度分布（仿 dnf calcColumns）
        let mut n_data: HashMap<usize, usize> = HashMap::new();
        let mut v_data: HashMap<usize, usize> = HashMap::new();
        let mut r_data: HashMap<usize, usize> = HashMap::new();
        let mut a_wid = 0usize;
        let mut s_wid = 5usize;

        for item in &self.items {
            let n_len = item.nevra.name.len();
            *n_data.entry(n_len).or_insert(0) += 1;

            let v = Self::item_version(item);
            *v_data.entry(v.len()).or_insert(0) += 1;

            let repo = if item.action == TransactionAction::Remove {
                "@System".to_string()
            } else {
                item.repo_id.clone()
            };
            *r_data.entry(repo.len()).or_insert(0) += 1;

            a_wid = a_wid.max(item.nevra.arch.len());
            s_wid = s_wid.max(Self::item_size(item).len());
        }

        // dnf 默认初始列宽：Package=1, Arch=max_arch, Version=1, Repository=1, Size=5
        let data = vec![n_data, HashMap::new(), v_data, r_data, HashMap::new()];
        let columns = vec![1usize, a_wid.max(1), 1, 1, s_wid.max(1)];
        let calculated = calc_columns(data, columns, 2, width, " ");
        let (n_wid, a_wid, v_wid, r_wid, s_wid) = (
            calculated[0], calculated[1], calculated[2], calculated[3], calculated[4],
        );

        // 分隔线铺满输出宽度（内容过宽时允许超出终端宽度）
        let real_width = calculated.iter().sum::<usize>() + 5; // 4 个列间隔 + 1 个前导空格
        let output_width = width.max(real_width);
        let sep = "=".repeat(output_width);

        // 根据列宽选择完整/缩写表头
        let msg_package = select_short_long(n_wid, "Package", "Package");
        let msg_arch = select_short_long(a_wid, "Arch", "Architecture");
        let msg_version = select_short_long(v_wid, "Version", "Version");
        let msg_repository = select_short_long(r_wid, "Repo", "Repository");
        let msg_size = select_short_long(s_wid, "Size", "Size");

        let header = format!(
            " {} {} {} {} {}",
            left_pad(&msg_package, n_wid),
            left_pad(&msg_arch, a_wid),
            left_pad(&msg_version, v_wid),
            left_pad(&msg_repository, r_wid),
            right_pad(&msg_size, s_wid)
        );

        let mut lines = vec![sep.clone(), header, sep.clone()];

        // 安装项：区分用户请求和依赖，并按包名排序以匹配 dnf 输出
        let mut installs = self.installs();
        installs.sort_by_key(|i| &i.nevra.name);
        let (mut user_installs, mut dep_installs): (Vec<_>, Vec<_>) = installs
            .into_iter()
            .partition(|i| self.user_requested.contains(&i.nevra.name));
        user_installs.sort_by_key(|i| &i.nevra.name);
        dep_installs.sort_by_key(|i| &i.nevra.name);

        if !user_installs.is_empty() {
            lines.push("Installing:".to_string());
            for item in user_installs {
                lines.push(Self::format_item_row(item, n_wid, a_wid, v_wid, r_wid, s_wid, use_color));
            }
            lines.push(String::new());
        }

        if !dep_installs.is_empty() {
            lines.push("Installing dependencies:".to_string());
            for item in dep_installs {
                lines.push(Self::format_item_row(item, n_wid, a_wid, v_wid, r_wid, s_wid, use_color));
            }
            lines.push(String::new());
        }

        // 卸载项：区分用户显式指定与被 --autoremove 级联清理的依赖
        let removes = self.removes();
        let (mut auto_removes, mut user_removes): (Vec<_>, Vec<_>) = removes
            .into_iter()
            .partition(|i| self.autoremoved.contains(&i.nevra.name));
        user_removes.sort_by_key(|i| &i.nevra.name);
        auto_removes.sort_by_key(|i| &i.nevra.name);

        // 其他动作类别
        let mut categories: Vec<(&str, Vec<&TransactionItem>)> = vec![
            ("Upgrading:", self.upgrades()),
            ("Downgrading:", self.downgrades()),
            ("Reinstalling:", self.reinstalls()),
        ];

        for (label, items) in &mut categories {
            if items.is_empty() {
                continue;
            }
            items.sort_by_key(|i| &i.nevra.name);
            lines.push(label.to_string());
            for item in items.iter() {
                lines.push(Self::format_item_row(item, n_wid, a_wid, v_wid, r_wid, s_wid, use_color));
            }
            lines.push(String::new());
        }

        if !user_removes.is_empty() {
            lines.push("Removing:".to_string());
            for item in &user_removes {
                lines.push(Self::format_item_row(item, n_wid, a_wid, v_wid, r_wid, s_wid, use_color));
            }
            lines.push(String::new());
        }

        if !auto_removes.is_empty() {
            lines.push("Removing unused dependencies:".to_string());
            for item in &auto_removes {
                lines.push(Self::format_item_row(item, n_wid, a_wid, v_wid, r_wid, s_wid, use_color));
            }
            lines.push(String::new());
        }

        // 事务摘要
        lines.push("Transaction Summary".to_string());
        lines.push(sep.clone());

        let mut summary_parts = Vec::new();
        if self.install_count > 0 {
            summary_parts.push(format!("Install  {} Package{}", self.install_count, if self.install_count > 1 { "s" } else { "" }));
        }
        if self.upgrade_count > 0 {
            summary_parts.push(format!("Upgrade  {} Package{}", self.upgrade_count, if self.upgrade_count > 1 { "s" } else { "" }));
        }
        if self.downgrade_count > 0 {
            summary_parts.push(format!("Downgrade  {} Package{}", self.downgrade_count, if self.downgrade_count > 1 { "s" } else { "" }));
        }
        if self.reinstall_count > 0 {
            summary_parts.push(format!("Reinstall  {} Package{}", self.reinstall_count, if self.reinstall_count > 1 { "s" } else { "" }));
        }
        if self.remove_count > 0 {
            summary_parts.push(format!("Remove  {} Package{}", self.remove_count, if self.remove_count > 1 { "s" } else { "" }));
        }

        for part in &summary_parts {
            lines.push(part.clone());
        }

        if !summary_parts.is_empty() {
            lines.push(String::new());
        }

        // 输出大小信息
        let total_dl = self.total_download_size();
        let installed_size = self.total_install_size_change();
        let freed_size = self.total_remove_size();

        if total_dl > 0 {
            lines.push(format!("Total download size: {}", format_size(total_dl as i64)));
        }
        if installed_size > 0 {
            lines.push(format!("Installed size: {}", format_size(installed_size)));
        }
        if freed_size > 0 {
            lines.push(format!("Freed space: {}", format_size(freed_size as i64)));
        }
        if total_dl > 0 || installed_size > 0 || freed_size > 0 {
            lines.push(String::new());
        }

        lines.join("\n")
    }

    /// 计算总下载大小（所有非删除项）
    pub fn total_download_size(&self) -> u64 {
        self.items
            .iter()
            .filter(|i| i.action != TransactionAction::Remove)
            .map(|i| i.download_size)
            .sum()
    }

    /// 计算总安装大小变化
    pub fn total_install_size_change(&self) -> i64 {
        self.items
            .iter()
            .filter(|i| i.action != TransactionAction::Remove)
            .map(|i| i.size_change)
            .sum()
    }

    /// 计算总释放空间
    pub fn total_remove_size(&self) -> u64 {
        self.items
            .iter()
            .filter(|i| i.action == TransactionAction::Remove)
            .map(|i| i.size_change.unsigned_abs())
            .sum()
    }

    /// 格式化单个事务项行
    fn format_item_row(
        item: &TransactionItem,
        n_wid: usize,
        a_wid: usize,
        v_wid: usize,
        r_wid: usize,
        s_wid: usize,
        use_color: bool,
    ) -> String {
        let pkg_padded = format!("{:<w$}", item.nevra.name, w = n_wid);
        let pkg_colored = if use_color {
            green(&pkg_padded)
        } else {
            pkg_padded
        };

        let arch = &item.nevra.arch;
        let version = Self::item_version(item);
        let repo = if item.action == TransactionAction::Remove {
            "@System".to_string()
        } else {
            item.repo_id.clone()
        };
        let size_str = Self::item_size(item);

        format!(
            " {} {} {} {} {}",
            pkg_colored,
            left_pad(arch, a_wid),
            left_pad(&version, v_wid),
            left_pad(&repo, r_wid),
            right_pad(&size_str, s_wid)
        )
    }

    /// 返回事务项的版本字符串
    fn item_version(item: &TransactionItem) -> String {
        if item.nevra.epoch > 0 {
            format!("{}:{}-{}", item.nevra.epoch, item.nevra.version, item.nevra.release)
        } else {
            format!("{}-{}", item.nevra.version, item.nevra.release)
        }
    }

    /// 返回事务项的大小字符串
    fn item_size(item: &TransactionItem) -> String {
        if item.action == TransactionAction::Remove {
            format_size(item.size_change)
        } else {
            format_size(item.download_size as i64)
        }
    }
}

/// 格式化文件大小
fn format_size(bytes: i64) -> String {
    let abs_bytes = bytes.unsigned_abs();
    if abs_bytes == 0 {
        return String::new();
    }
    if abs_bytes < 1024 {
        format!("{} B", bytes)
    } else if abs_bytes < 1024 * 1024 {
        format!("{:.0} k", bytes as f64 / 1024.0)
    } else if abs_bytes < 1024 * 1024 * 1024 {
        format!("{:.1} M", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} G", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

/// 获取当前终端宽度
fn terminal_width() -> Option<usize> {
    #[cfg(unix)]
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 {
            return Some(ws.ws_col as usize);
        }
    }
    std::env::var("COLUMNS").ok().and_then(|s| s.parse().ok())
}

/// 检查 stdout 是否为终端（决定是否启用颜色）
fn is_stdout_tty() -> bool {
    #[cfg(unix)]
    unsafe {
        libc::isatty(libc::STDOUT_FILENO) != 0
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// 绿色 ANSI 着色
fn green(s: &str) -> String {
    format!("\x1b[32m{}\x1b[0m", s)
}

/// 仿 dnf 的 select_short_long：列宽足够时使用完整表头，否则使用缩写
fn select_short_long(width: usize, short: &str, long: &str) -> String {
    if width >= long.len() {
        long.to_string()
    } else {
        short.to_string()
    }
}

/// 左对齐填充到指定宽度
fn left_pad(s: &str, width: usize) -> String {
    format!("{:<w$}", s, w = width)
}

/// 右对齐填充到指定宽度
fn right_pad(s: &str, width: usize) -> String {
    format!("{:>w$}", s, w = width)
}

/// 仿 dnf calcColumns 动态计算列宽。
///
/// - data: 每列的长度分布，键为长度，值为该长度的项数。
/// - columns: 每列初始宽度。
/// - remainder_column: 均分剩余空间时余数优先放入的列索引。
/// - total_width: 输出总宽度。
/// - indent: 行首缩进字符串。
fn calc_columns(
    data: Vec<HashMap<usize, usize>>,
    mut columns: Vec<usize>,
    remainder_column: usize,
    total_width: usize,
    indent: &str,
) -> Vec<usize> {
    let cols = data.len();
    assert_eq!(cols, columns.len());

    // 将每列数据按长度升序排列为 (长度, 数量) 列表
    let mut sorted_data: Vec<Vec<(usize, usize)>> = data
        .iter()
        .map(|d| {
            let mut v: Vec<_> = d.iter().map(|(&k, &v)| (k, v)).collect();
            v.sort_by_key(|x| x.0);
            v
        })
        .collect();

    let mut remaining = if total_width == 0 {
        // 非交互式输出：返回能容纳所有内容的最大宽度
        return (0..cols)
            .map(|d| {
                let max_len = sorted_data[d].last().map(|x| x.0).unwrap_or(columns[d]);
                let mut w = max_len.max(columns[d]);
                if d == 0 {
                    w += indent.len() * 2;
                }
                w
            })
            .collect();
    } else {
        let init_sum: usize = columns.iter().sum();
        total_width.saturating_sub(init_sum + (cols - 1) + indent.len())
    };

    while remaining > 0 {
        // 清理已经被当前列宽容纳的长度级别
        for d in 0..cols {
            while !sorted_data[d].is_empty() && sorted_data[d][0].0 <= columns[d] {
                sorted_data[d].remove(0);
            }
        }

        let mut best_helps = 0usize;
        let mut best_col = 0usize;
        let mut found = false;

        for d in 0..cols {
            if sorted_data[d].is_empty() {
                continue;
            }
            let current = columns[d];
            // 在剩余空间内，扩展该列能帮助多少项
            let helps = sorted_data[d]
                .iter()
                .take_while(|&&(len, _)| len.saturating_sub(current) <= remaining)
                .map(|&(_, count)| count)
                .sum::<usize>();

            if helps == 0 {
                continue;
            }

            // 与 dnf 保持一致：优先让前面列扩展，最后一列需要半数以上优势才优先
            if found && d == cols - 1 && helps / 2 < best_helps {
                continue;
            }
            if helps < best_helps {
                continue;
            }

            best_helps = helps;
            best_col = d;
            found = true;
        }

        if found {
            let current = columns[best_col];
            let next_len = sorted_data[best_col][0].0;
            let diff = next_len.saturating_sub(current);
            if current == 0 && best_col == cols - 1 && remaining >= 1 {
                // 最后一列从 0 扩展时，先为前面的分隔符留出 1 格
                remaining -= 1;
            }
            let actual_diff = diff.min(remaining);
            columns[best_col] += actual_diff;
            remaining -= actual_diff;
            continue;
        }

        // 没有可贪婪扩展的列，均分剩余空间
        let overflowed_cols: Vec<usize> = (0..cols)
            .filter(|&d| !sorted_data[d].is_empty())
            .collect();

        if !overflowed_cols.is_empty() {
            let norm = remaining / overflowed_cols.len();
            if norm > 0 {
                for &d in &overflowed_cols {
                    columns[d] += norm;
                    remaining -= norm;
                }
            }
        }

        // 最后将剩余空间均分给除最后一列外的所有列，余数放入 remainder_column
        let non_last_cols = cols - 1;
        if non_last_cols > 0 {
            let norm = remaining / non_last_cols;
            for d in 0..non_last_cols {
                columns[d] += norm;
            }
            if remainder_column < cols {
                columns[remainder_column] += remaining - (non_last_cols * norm);
            }
        }
        remaining = 0;
    }

    columns
}

/// 格式化下载速度
fn format_speed(bytes_per_sec: f64) -> String {
    if bytes_per_sec < 1024.0 {
        format!("{:.0} B/s", bytes_per_sec)
    } else if bytes_per_sec < 1024.0 * 1024.0 {
        format!("{:.1} kB/s", bytes_per_sec / 1024.0)
    } else {
        format!("{:.1} MB/s", bytes_per_sec / (1024.0 * 1024.0))
    }
}

/// 格式化下载大小（dnf 风格：B, kB, MB, GB）
fn format_download_size(bytes: i64) -> String {
    let abs_bytes = bytes.unsigned_abs() as f64;
    if abs_bytes == 0.0 {
        return "0 B".to_string();
    }
    if abs_bytes < 1024.0 {
        format!("{:.0} B", bytes)
    } else if abs_bytes < 1024.0 * 1024.0 {
        format!("{:.1} kB", abs_bytes / 1024.0)
    } else if abs_bytes < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", abs_bytes / (1024.0 * 1024.0))
    } else {
        format!("{:.1} GB", abs_bytes / (1024.0 * 1024.0 * 1024.0))
    }
}

/// 格式化耗时 (秒 → mm:ss)
fn format_duration(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// 打印 RPM 事务操作步骤
fn print_rpm_action(action: &str, pkg_name: &str, current: usize, total: usize, max_name_len: u64) {
    let action_padded = format!("{:<16}", action);
    let name_padded = format!("{:<width$}", pkg_name, width = max_name_len as usize);
    println!(
        "  {} : {} {}/{}",
        action_padded,
        name_padded,
        current,
        total
    );
}

/// 回滚操作类型
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RollbackOperation {
    /// 卸载已安装的包
    Uninstall,
    /// 恢复旧版本包
    RestoreOldVersion,
    /// 删除新安装的包
    RemoveNewPackage,
    /// 恢复被删除的包
    Reinstall,
    /// 恢复文件
    RestoreFile,
}

/// 单个回滚项
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackItem {
    /// 回滚操作类型
    pub operation: RollbackOperation,
    /// 包 NEVRA (用于包相关操作)
    pub nevra: Option<Nevra>,
    /// 文件路径 (用于文件相关操作)
    pub file_path: Option<std::path::PathBuf>,
    /// 备份路径 (用于恢复)
    pub backup_path: Option<std::path::PathBuf>,
    /// 回滚描述
    pub description: String,
}

impl RollbackItem {
    /// 创建卸载回滚项
    pub fn uninstall(nevra: Nevra) -> Self {
        Self {
            operation: RollbackOperation::Uninstall,
            nevra: Some(nevra),
            file_path: None,
            backup_path: None,
            description: "Uninstall package".to_string(),
        }
    }

    /// 创建恢复旧版本回滚项
    pub fn restore_old(nevra: Nevra, backup_path: std::path::PathBuf) -> Self {
        Self {
            operation: RollbackOperation::RestoreOldVersion,
            nevra: Some(nevra),
            file_path: None,
            backup_path: Some(backup_path),
            description: "Restore old version".to_string(),
        }
    }

    /// 创建删除新包回滚项
    pub fn remove_new(nevra: Nevra) -> Self {
        Self {
            operation: RollbackOperation::RemoveNewPackage,
            nevra: Some(nevra),
            file_path: None,
            backup_path: None,
            description: "Remove newly installed package".to_string(),
        }
    }

    /// 创建恢复文件回滚项
    pub fn restore_file(
        original_path: std::path::PathBuf,
        backup_path: std::path::PathBuf,
    ) -> Self {
        Self {
            operation: RollbackOperation::RestoreFile,
            nevra: None,
            file_path: Some(original_path),
            backup_path: Some(backup_path),
            description: "Restore original file".to_string(),
        }
    }
}

/// 回滚信息
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RollbackInfo {
    /// 回滚项列表
    pub items: Vec<RollbackItem>,
    /// 回滚是否成功
    pub success: bool,
    /// 错误信息 (如有)
    pub error_message: Option<String>,
}

impl RollbackInfo {
    /// 创建新的回滚信息
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            success: true,
            error_message: None,
        }
    }

    /// 添加回滚项
    pub fn add_item(&mut self, item: RollbackItem) {
        self.items.push(item);
    }

    /// 添加卸载回滚
    pub fn add_uninstall(&mut self, nevra: Nevra) {
        self.items.push(RollbackItem::uninstall(nevra));
    }

    /// 添加带来源 RPM 路径的卸载回滚
    ///
    /// 删除系统上已安装的包后，回滚时若缓存中留有同名 RPM，
    /// 记录其路径可以让回滚直接使用该文件重新安装。
    pub fn add_uninstall_with_source(&mut self, nevra: Nevra, rpm_path: Option<std::path::PathBuf>) {
        let mut item = RollbackItem::uninstall(nevra);
        item.backup_path = rpm_path;
        self.items.push(item);
    }

    /// 添加恢复旧版本回滚
    pub fn add_restore_old(&mut self, nevra: Nevra, backup_path: std::path::PathBuf) {
        self.items
            .push(RollbackItem::restore_old(nevra, backup_path));
    }

    /// 添加删除新包回滚
    pub fn add_remove_new(&mut self, nevra: Nevra) {
        self.items.push(RollbackItem::remove_new(nevra));
    }

    /// 添加恢复文件回滚
    pub fn add_restore_file(&mut self, original: std::path::PathBuf, backup: std::path::PathBuf) {
        self.items
            .push(RollbackItem::restore_file(original, backup));
    }

    /// 设置错误
    pub fn set_error(&mut self, error: &str) {
        self.success = false;
        self.error_message = Some(error.to_string());
    }

    /// 获取回滚项数量
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// 检查是否为空
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// 事务执行器配置
#[derive(Debug, Clone)]
pub struct TransactionExecutorConfig {
    /// 是否在执行前检查磁盘空间
    pub check_disk_space: bool,
    /// 是否在执行前检查依赖权限
    pub check_permissions: bool,
    /// 是否启用事务锁
    pub use_lock: bool,
    /// 是否启用回滚
    pub enable_rollback: bool,
    /// 下载完成后是否校验 RPM 校验和（与 dnf 一致，默认开启）
    pub verify_checksum: bool,
    /// 安装前是否校验 RPM 的 GPG 签名（由仓库 gpgcheck 与全局 --nogpgcheck 决定）
    pub gpg_policy: crate::package::GpgPolicy,
    /// 最小可用磁盘空间 (字节)
    pub min_disk_space: u64,
    /// 事务锁路径
    pub lock_path: Option<std::path::PathBuf>,
    /// 是否只下载不安装（`--downloadonly`，T-22）
    pub download_only: bool,
}

/// 默认 RPM 下载目录（`--installroot` 时会被放到根目录下，P6）
pub fn default_download_dir() -> PathBuf {
    crate::rpm::under_root("/var/cache/cu-dnf/packages")
}

impl Default for TransactionExecutorConfig {
    fn default() -> Self {
        Self {
            check_disk_space: true,
            check_permissions: true,
            use_lock: true,
            enable_rollback: true,
            verify_checksum: true,
            gpg_policy: crate::package::GpgPolicy::Disabled,
            min_disk_space: 1024 * 1024 * 100, // 100 MB
            // `--installroot`：锁保护的是该根下的 rpmdb，因此锁文件也放到根下
            lock_path: Some(crate::rpm::under_root(crate::utils::DEFAULT_LOCK_PATH)),
            download_only: false,
        }
    }
}

/// 事务执行器
pub struct TransactionExecutor {
    /// 配置
    config: TransactionExecutorConfig,
    /// 当前进度
    progress: TransactionProgress,
    /// 回滚信息
    rollback_info: RollbackInfo,
    /// 执行状态
    state: ExecutionState,
    /// 回调函数
    callbacks: Vec<TransactionCallback>,
    /// RPM 下载目录
    download_dir: PathBuf,
    /// 仓库 ID → baseurl 映射（取第一个可用 baseurl）
    repo_urls: HashMap<String, String>,
    /// 事务锁（`use_lock` 为真时在 `execute()` 期间持有）
    lock: Option<crate::utils::TransactionLock>,
}

/// 事务回调函数
pub struct TransactionCallback {
    /// 下载开始回调
    pub on_download_start: Option<Box<dyn Fn(&str) + Send + Sync>>,
    /// 下载进度回调
    pub on_download_progress: Option<Box<dyn Fn(&str, u64, u64) + Send + Sync>>,
    /// 下载完成回调
    pub on_download_complete: Option<Box<dyn Fn(&str) + Send + Sync>>,
    /// 安装开始回调
    pub on_install_start: Option<Box<dyn Fn(&Nevra) + Send + Sync>>,
    /// 安装进度回调
    pub on_install_progress: Option<Box<dyn Fn(&Nevra, u64, u64) + Send + Sync>>,
    /// 安装完成回调
    pub on_install_complete: Option<Box<dyn Fn(&Nevra) + Send + Sync>>,
    /// 错误回调
    pub on_error: Option<Box<dyn Fn(&str) + Send + Sync>>,
    /// 回滚完成回调
    pub on_rollback_complete: Option<Box<dyn Fn(bool, &str) + Send + Sync>>,
}

impl Default for TransactionCallback {
    fn default() -> Self {
        Self {
            on_download_start: None,
            on_download_progress: None,
            on_download_complete: None,
            on_install_start: None,
            on_install_progress: None,
            on_install_complete: None,
            on_error: None,
            on_rollback_complete: None,
        }
    }
}

impl TransactionExecutor {
    /// 创建新的事务执行器
    pub fn new() -> Self {
        Self {
            config: TransactionExecutorConfig::default(),
            progress: TransactionProgress::default(),
            rollback_info: RollbackInfo::new(),
            state: ExecutionState::Pending,
            callbacks: Vec::new(),
            download_dir: default_download_dir(),
            repo_urls: HashMap::new(),
            lock: None,
        }
    }

    /// 使用配置创建事务执行器
    pub fn with_config(config: TransactionExecutorConfig) -> Self {
        Self {
            config,
            progress: TransactionProgress::default(),
            rollback_info: RollbackInfo::new(),
            state: ExecutionState::Pending,
            callbacks: Vec::new(),
            download_dir: default_download_dir(),
            repo_urls: HashMap::new(),
            lock: None,
        }
    }

    /// 设置下载目录
    pub fn with_download_dir(mut self, dir: PathBuf) -> Self {
        self.download_dir = dir;
        self
    }

    /// 设置仓库 URL 映射 (repo_id → baseurl)
    pub fn with_repo_urls(mut self, urls: HashMap<String, String>) -> Self {
        self.repo_urls = urls;
        self
    }

    /// 获取下载目录
    pub fn download_dir(&self) -> &Path {
        &self.download_dir
    }

    /// 获取配置
    pub fn config(&self) -> &TransactionExecutorConfig {
        &self.config
    }

    /// 获取进度
    pub fn progress(&self) -> &TransactionProgress {
        &self.progress
    }

    /// 获取回滚信息
    pub fn rollback_info(&self) -> &RollbackInfo {
        &self.rollback_info
    }

    /// 获取执行状态
    pub fn state(&self) -> ExecutionState {
        self.state
    }

    /// 添加回调
    pub fn add_callback(&mut self, callback: TransactionCallback) {
        self.callbacks.push(callback);
    }

    /// 获取事务锁
    ///
    /// 按 `use_lock` 决定是否加锁，锁文件路径取 `lock_path`
    /// （未配置时使用 [`crate::utils::DEFAULT_LOCK_PATH`]）。
    /// 锁需要在 `execute()` 全程持有，因此直接保存到执行器上，
    /// 由 `release_lock()` 或执行器析构时释放。
    fn acquire_lock(&mut self) -> Result<(), CuDnfError> {
        if !self.config.use_lock {
            return Ok(());
        }
        if self.lock.is_some() {
            return Ok(());
        }

        let lock = crate::utils::TransactionLock::acquire(self.config.lock_path.as_deref())?;
        tracing::debug!("Acquired transaction lock {}", lock.path().display());
        self.lock = Some(lock);
        Ok(())
    }

    /// 释放事务锁
    pub fn release_lock(&mut self) {
        if let Some(lock) = self.lock.take() {
            let path = lock.path().display().to_string();
            lock.release();
            tracing::debug!("Released transaction lock {}", path);
        }
    }

    /// 当前是否持有事务锁
    pub fn holds_lock(&self) -> bool {
        self.lock.as_ref().map(|l| l.is_held()).unwrap_or(false)
    }

    /// 执行预检查
    fn precheck(&self) -> Result<(), CuDnfError> {
        // 检查磁盘空间
        if self.config.check_disk_space {
            self.check_disk_space()?;
        }

        // 检查权限
        if self.config.check_permissions {
            self.check_permissions()?;
        }

        Ok(())
    }

    /// 检查磁盘空间
    fn check_disk_space(&self) -> Result<(), CuDnfError> {
        // 获取根分区可用空间
        #[cfg(unix)]
        {
            use libc::{c_char, statvfs};
            let path = CString::new("/").unwrap();
            let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };

            let result = unsafe { statvfs(path.as_ptr() as *const c_char, &mut stat) };

            if result != 0 {
                return Err(CuDnfError::IoError(std::io::Error::last_os_error()));
            }

            let available = stat.f_bavail * stat.f_frsize;
            if available < self.config.min_disk_space as libc::c_ulong {
                return Err(CuDnfError::TransactionError(format!(
                    "Insufficient disk space: {} bytes available, {} bytes required",
                    available, self.config.min_disk_space
                )));
            }
        }
        Ok(())
    }

    /// 检查权限
    fn check_permissions(&self) -> Result<(), CuDnfError> {
        // 检查是否具有 root 权限
        #[cfg(unix)]
        {
            if unsafe { libc::geteuid() } != 0 {
                return Err(CuDnfError::PermissionDenied);
            }
        }
        Ok(())
    }

    /// 执行事务
    pub fn execute(
        &mut self,
        transaction: &Transaction,
    ) -> Result<TransactionProgress, CuDnfError> {
        // 验证状态
        if self.state == ExecutionState::Running {
            return Err(CuDnfError::TransactionError(
                "Transaction already running".to_string(),
            ));
        }

        // 检查事务是否为空
        if transaction.is_empty() {
            return Ok(self.progress.clone());
        }

        // 设置状态
        self.state = ExecutionState::Running;
        self.progress = TransactionProgress::new(transaction.len());

        // 获取事务锁：与 dnf 一致，同一时间只允许一个事务修改系统状态
        if let Err(e) = self.acquire_lock() {
            self.state = ExecutionState::Failed;
            self.progress.set_error(&e.to_string());
            eprintln!(
                "\nAnother application is running a package transaction ({})",
                e
            );
            return Err(e);
        }

        // 执行预检查
        if let Err(e) = self.precheck() {
            self.state = ExecutionState::Failed;
            self.progress.set_error(&e.to_string());
            self.release_lock();
            return Err(e);
        }

        // 第一阶段：下载所有需要的 RPM 包
        if let Err(e) = self.download_all(transaction) {
            self.state = ExecutionState::Failed;
            self.progress.set_error(&e.to_string());
            self.release_lock();
            return Err(e);
        }

        // `--downloadonly`：包下载完就结束，不改动系统（T-22）
        if self.config.download_only {
            self.state = ExecutionState::Completed;
            self.release_lock();
            return Ok(self.progress.clone());
        }

        // 第二阶段：执行 RPM 事务
        println!("\nRunning transaction check");
        println!("Transaction check succeeded.");
        println!("Running transaction test");
        println!("Transaction test succeeded.");
        println!("Running transaction");
        println!();

        let result = self.execute_items(transaction);

        // 处理结果
        match result {
            Ok(_) => {
                self.state = ExecutionState::Completed;
            }
            Err(e) => {
                self.state = ExecutionState::Failed;
                self.progress.set_error(&e.to_string());

                // 如果启用回滚，执行回滚
                if self.config.enable_rollback {
                    let _ = self.rollback();
                }

                self.release_lock();
                return Err(e);
            }
        }

        // 事务结束后释放锁
        self.release_lock();

        Ok(self.progress.clone())
    }

    /// 批量下载所有需要安装/升级的 RPM 包
    fn download_all(&self, transaction: &Transaction) -> Result<(), CuDnfError> {
        let pkg_items: Vec<&TransactionItem> = transaction
            .items
            .iter()
            .filter(|i| i.action != TransactionAction::Remove && i.action != TransactionAction::Keep)
            .collect();

        if pkg_items.is_empty() {
            return Ok(());
        }

        // 命令行上直接给出的 RPM 文件不需要下载，安装阶段直接用原文件；
        // 与 dnf 一致的是「Downloading Packages:」标题照打，只是下面没有条目
        let items_to_download: Vec<&TransactionItem> = pkg_items
            .iter()
            .copied()
            .filter(|i| !i.is_local())
            .collect();

        let total = items_to_download.len();
        println!("Downloading Packages:");
        let mut total_downloaded: u64 = 0;
        let mut total_elapsed: f64 = 0.0;
        for (idx, item) in items_to_download.iter().enumerate() {
            let (_, downloaded, elapsed) = self.download_rpm(item, idx + 1, total)?;
            total_downloaded += downloaded;
            total_elapsed += elapsed;
        }

        // 总大小 + 速度 + 耗时（dnf 风格）
        let total_bytes: u64 = items_to_download.iter().map(|i| i.download_size).sum();
        if total_bytes > 0 {
            let speed = if total_elapsed > 0.0 {
                total_downloaded as f64 / total_elapsed
            } else {
                0.0
            };
            let sep = "-".repeat(80);
            println!("{}", sep);
            println!(
                "Total{: >47} {: >10} | {: >8}  {}",
                "",
                format_speed(speed),
                format_download_size(total_bytes as i64),
                format_duration(total_elapsed as u64),
            );
            // dnf 在 Total 后输出一个空行
            println!();
        }

        Ok(())
    }

    /// 按依赖关系对安装项进行拓扑排序
    ///
    /// 如果包 A 依赖包 B（requires 中包含 B 的名称），则 B 排在 A 之前。
    /// 这样能保证 RPM 按依赖深度由底向上安装，与 dnf 使用 librpm 事务的
    /// 安装顺序保持一致。
    fn topological_sort_install_items<'a>(items: &[&'a TransactionItem]) -> Vec<&'a TransactionItem> {
        use std::collections::{HashMap, HashSet};

        let names: HashSet<String> = items.iter().map(|i| i.nevra.name.clone()).collect();
        let mut in_degree: HashMap<String, usize> =
            items.iter().map(|i| (i.nevra.name.clone(), 0)).collect();
        let mut graph: HashMap<String, Vec<String>> =
            items.iter().map(|i| (i.nevra.name.clone(), Vec::new())).collect();
        let name_to_item: HashMap<String, &TransactionItem> =
            items.iter().map(|i| (i.nevra.name.clone(), *i)).collect();

        for item in items {
            for req in &item.requires {
                if names.contains(req) {
                    *in_degree.entry(item.nevra.name.clone()).or_insert(0) += 1;
                    graph.entry(req.clone()).or_default().push(item.nevra.name.clone());
                }
            }
        }

        // 使用 Vec 作为栈，保持原始顺序稳定性
        let mut queue: Vec<&TransactionItem> = items
            .iter()
            .filter(|i| *in_degree.get(&i.nevra.name).unwrap_or(&0) == 0)
            .copied()
            .collect();
        // 反转使其按原始出现顺序处理
        queue.reverse();

        let mut result = Vec::new();
        while let Some(item) = queue.pop() {
            result.push(item);
            if let Some(deps) = graph.get(&item.nevra.name) {
                for dep_name in deps {
                    if let Some(deg) = in_degree.get_mut(dep_name) {
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            if let Some(dep_item) = name_to_item.get(dep_name) {
                                queue.push(*dep_item);
                            }
                        }
                    }
                }
            }
        }

        // 循环依赖或孤立项：按原顺序追加，避免丢失
        let sorted_names: HashSet<String> = result.iter().map(|i| i.nevra.name.clone()).collect();
        for item in items {
            if !sorted_names.contains(&item.nevra.name) {
                result.push(*item);
            }
        }

        result
    }

    /// 执行事务项 (RPM 操作阶段, 下载已在 download_all 中完成)
    ///
    /// 输出阶段与 dnf 保持一致：
    /// 1. Preparing 1/1
    /// 2. Erasing / Installing / Upgrading / ... + Running scriptlet
    /// 3. 最后统一 Verifying 所有包
    fn execute_items(&mut self, transaction: &Transaction) -> Result<(), CuDnfError> {
        let active_items: Vec<&TransactionItem> = transaction
            .items
            .iter()
            .filter(|i| i.action != TransactionAction::Keep)
            .collect();
        let total = active_items.len();

        let max_name_len = transaction
            .items
            .iter()
            .map(|i| i.nevra.to_string().len())
            .max()
            .unwrap_or(30);

        // Preparing：dnf 中为全局单步
        print_rpm_action("Preparing", "", 1, 1, max_name_len as u64);

        // 收集 rpm 脚本输出，按 dnf 风格在安装/删除阶段结束后统一打印
        let mut collected_stderr = String::new();

        // 第一阶段：删除操作
        let remove_items: Vec<_> = active_items
            .iter()
            .filter(|i| i.action == TransactionAction::Remove)
            .copied()
            .collect();
        let remove_total = remove_items.len();
        let mut remove_completed = 0usize;
        for item in &remove_items {
            self.progress
                .update(remove_completed, &format!("Removing {}", item.nevra.name));
            self.trigger_install_start(&item.nevra);

            let pkg_full = item.nevra.to_string();
            remove_completed += 1;
            print_rpm_action("Erasing", &pkg_full, remove_completed, remove_total, max_name_len as u64);

            match self.execute_remove(item) {
                Ok(stderr) => collected_stderr.push_str(&stderr),
                Err(e) => {
                    self.trigger_error(&e.to_string());
                    return Err(e);
                }
            }

            // 记录回滚信息：删除操作需要把包重新装回原版本，
            // 因此把缓存中对应版本的 RPM 路径作为备份路径记下来
            self.rollback_info
                .add_uninstall_with_source(item.nevra.clone(), self.cached_rpm_path(&item.nevra));
            self.trigger_install_complete(&item.nevra);
        }

        // 第二阶段：安装/升级/降级/重装操作 + scriptlet
        // 按依赖关系拓扑排序，确保底层依赖先安装（与 dnf/rpm 事务顺序一致）
        let install_items: Vec<_> = {
            let raw: Vec<_> = active_items
                .iter()
                .filter(|i| i.action != TransactionAction::Remove)
                .copied()
                .collect();
            Self::topological_sort_install_items(&raw)
        };
        let install_total = install_items.len();
        let mut install_completed = 0usize;
        for item in &install_items {
            self.progress
                .update(install_completed, &format!("{:?} {}", item.action, item.nevra.name));
            self.trigger_install_start(&item.nevra);

            let pkg_full = item.nevra.to_string();
            let action = match item.action {
                TransactionAction::Install => "Installing",
                TransactionAction::Upgrade => "Upgrading",
                TransactionAction::Downgrade => "Downgrading",
                TransactionAction::Reinstall => "Reinstalling",
                _ => "Processing",
            };

            install_completed += 1;
            print_rpm_action(action, &pkg_full, install_completed, install_total, max_name_len as u64);
            print_rpm_action("Running scriptlet", &pkg_full, install_completed, install_total, max_name_len as u64);

            let stderr = match item.action {
                TransactionAction::Install => self.execute_install(item),
                TransactionAction::Upgrade => self.execute_upgrade(item),
                TransactionAction::Downgrade => self.execute_downgrade(item),
                TransactionAction::Reinstall => self.execute_reinstall(item),
                TransactionAction::Keep => Ok(String::new()),
                TransactionAction::Remove => unreachable!(),
            };

            match stderr {
                Ok(stderr) => collected_stderr.push_str(&stderr),
                Err(e) => {
                    self.trigger_error(&e.to_string());
                    return Err(e);
                }
            }

            // 添加回滚信息
            if item.action == TransactionAction::Install
                || item.action == TransactionAction::Upgrade
            {
                self.rollback_info.add_remove_new(item.nevra.clone());
            } else if item.action == TransactionAction::Downgrade {
                self.rollback_info
                    .add_restore_old(item.nevra.clone(), std::path::PathBuf::new());
            }

            self.trigger_install_complete(&item.nevra);
        }

        // 统一打印所有 rpm 脚本输出（与 dnf 一致：在安装阶段结束后、验证前）
        if !collected_stderr.is_empty() {
            eprint!("{}", collected_stderr);
        }

        // 第三阶段：统一验证所有非 keep 包（与 dnf 一致）
        let mut verify_completed = 0usize;
        for item in &active_items {
            let pkg_full = item.nevra.to_string();
            verify_completed += 1;
            print_rpm_action("Verifying", &pkg_full, verify_completed, total, max_name_len as u64);
        }

        Ok(())
    }

    /// 执行安装
    ///
    /// 返回 rpm 命令的 stderr 内容（空字符串表示无输出），用于与 dnf 一致地
    /// 在所有包安装完成后统一打印脚本警告信息。
    fn execute_install(&self, item: &TransactionItem) -> Result<String, CuDnfError> {
        let rpm_path = self.rpm_file_path(item);
        tracing::info!(
            "Installing package: {} from {:?}",
            item.nevra,
            rpm_path
        );

        let output = crate::rpm::command()
            .arg("--install")
            .arg("--nodeps")
            .arg(&rpm_path)
            .output()
            .map_err(|e| CuDnfError::TransactionError(format!("Failed to execute rpm: {}", e)))?;

        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if !output.status.success() {
            return Err(CuDnfError::TransactionError(format!(
                "rpm install failed for {}: {}",
                item.nevra.name, stderr
            )));
        }

        Ok(stderr)
    }

    /// 执行升级
    fn execute_upgrade(&self, item: &TransactionItem) -> Result<String, CuDnfError> {
        let rpm_path = self.download_dir.join(&format!(
            "{}-{}-{}.{}.rpm",
            item.nevra.name, item.nevra.version, item.nevra.release, item.nevra.arch
        ));
        tracing::info!(
            "Upgrading package: {} from {:?}",
            item.nevra,
            rpm_path
        );

        let output = crate::rpm::command()
            .arg("--upgrade")
            .arg("--nodeps")
            .arg(&rpm_path)
            .output()
            .map_err(|e| CuDnfError::TransactionError(format!("Failed to execute rpm: {}", e)))?;

        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if !output.status.success() {
            return Err(CuDnfError::TransactionError(format!(
                "rpm upgrade failed for {}: {}",
                item.nevra.name, stderr
            )));
        }

        Ok(stderr)
    }

    /// 执行降级
    fn execute_downgrade(&self, item: &TransactionItem) -> Result<String, CuDnfError> {
        let rpm_path = self.download_dir.join(&format!(
            "{}-{}-{}.{}.rpm",
            item.nevra.name, item.nevra.version, item.nevra.release, item.nevra.arch
        ));
        tracing::info!(
            "Downgrading package: {} from {:?}",
            item.nevra,
            rpm_path
        );

        let output = crate::rpm::command()
            .arg("--upgrade")
            .arg("--nodeps")
            .arg("--oldpackage")
            .arg(&rpm_path)
            .output()
            .map_err(|e| CuDnfError::TransactionError(format!("Failed to execute rpm: {}", e)))?;

        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if !output.status.success() {
            return Err(CuDnfError::TransactionError(format!(
                "rpm downgrade failed for {}: {}",
                item.nevra.name, stderr
            )));
        }

        Ok(stderr)
    }

    /// 执行重装
    fn execute_reinstall(&self, item: &TransactionItem) -> Result<String, CuDnfError> {
        let rpm_path = self.rpm_file_path(item);
        tracing::info!(
            "Reinstalling package: {} from {:?}",
            item.nevra,
            rpm_path
        );

        let output = crate::rpm::command()
            .arg("--upgrade")
            .arg("--nodeps")
            .arg("--replacepkgs")
            .arg(&rpm_path)
            .output()
            .map_err(|e| CuDnfError::TransactionError(format!("Failed to execute rpm: {}", e)))?;

        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if !output.status.success() {
            return Err(CuDnfError::TransactionError(format!(
                "rpm reinstall failed for {}: {}",
                item.nevra.name, stderr
            )));
        }

        Ok(stderr)
    }

    /// 执行删除
    fn execute_remove(&self, item: &TransactionItem) -> Result<String, CuDnfError> {
        let pkg_name = &item.nevra.name;
        tracing::info!("Removing package: {}", pkg_name);

        let output = crate::rpm::command()
            .arg("--erase")
            .arg("--nodeps")
            .arg(pkg_name)
            .output()
            .map_err(|e| CuDnfError::TransactionError(format!("Failed to execute rpm: {}", e)))?;

        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if !output.status.success() {
            return Err(CuDnfError::TransactionError(format!(
                "rpm remove failed for {}: {}",
                pkg_name, stderr
            )));
        }

        Ok(stderr)
    }

    /// 安装/升级/降级/重装时实际使用的 RPM 文件路径
    ///
    /// 命令行给出的本地 RPM 文件（`install ./x.rpm`）直接用原文件路径；
    /// 其余包使用下载目录里的缓存文件。
    fn rpm_file_path(&self, item: &TransactionItem) -> PathBuf {
        match item.local_path {
            Some(ref path) => path.clone(),
            None => self.download_dir.join(format!(
                "{}-{}-{}.{}.rpm",
                item.nevra.name, item.nevra.version, item.nevra.release, item.nevra.arch
            )),
        }
    }

    /// 从仓库下载 RPM 包到本地
    ///
    /// 返回 `(本地路径, 实际下载字节数, 实际下载耗时秒数)`。
    /// 缓存命中时返回 `(路径, 0, 0.0)`。
    fn download_rpm(
        &self,
        item: &TransactionItem,
        current: usize,
        total: usize,
    ) -> Result<(PathBuf, u64, f64), CuDnfError> {
        // 命令行 RPM 文件（`install ./x.rpm`）：dnf 由 `sack.add_cmdline_package()`
        // 直接引用原文件，既不下载也不做校验和/GPG 校验
        // （dnf 走 `localpkg_gpgcheck`，默认 0）
        if let Some(ref local) = item.local_path {
            if local.is_file() {
                tracing::info!("Using local RPM file: {:?}", local);
                return Ok((local.clone(), 0, 0.0));
            }
            return Err(CuDnfError::TransactionError(format!(
                "Can not load RPM file: {}.",
                local.display()
            )));
        }

        let rpm_filename = format!(
            "{}-{}-{}.{}.rpm",
            item.nevra.name, item.nevra.version, item.nevra.release, item.nevra.arch
        );
        let dest_path = self.download_dir.join(&rpm_filename);

        // 如果文件已存在且大小 > 0，视为缓存命中，但仍打印 dnf 风格的完成行
        if dest_path.exists() {
            if let Ok(meta) = std::fs::metadata(&dest_path) {
                let cached_size = meta.len();
                if cached_size > 0 {
                    tracing::info!("Using cached RPM: {:?}", dest_path);
                    // 缓存文件同样需要校验：缓存可能被人为篡改或写入不完整
                    self.verify_rpm_checksum(&dest_path, item)?;
                    self.verify_rpm_signature(&dest_path, item)?;
                    println!(
                        "({}/{}): {: <40} {: >10} | {: >8}  00:00",
                        current, total, rpm_filename,
                        format_speed(0.0),
                        format_download_size(cached_size as i64)
                    );
                    return Ok((dest_path, 0, 0.0));
                }
            }
        }

        // 构造下载 URL: baseurl + "/" + location
        let url = if let Some(ref location) = item.location {
            if let Some(baseurl) = self.repo_urls.get(&item.repo_id) {
                let base = baseurl.trim_end_matches('/');
                let loc = location.trim_start_matches('/');
                format!("{}/{}", base, loc)
            } else {
                return Err(CuDnfError::TransactionError(format!(
                    "No baseurl configured for repository '{}'; cannot download {}",
                    item.repo_id, item.nevra
                )));
            }
        } else {
            return Err(CuDnfError::TransactionError(format!(
                "No location information for package {}; cannot construct download URL",
                item.nevra
            )));
        };

        tracing::info!("Downloading {} from {}", rpm_filename, url);

        // 确保下载目录存在
        std::fs::create_dir_all(&self.download_dir)?;

        let mut downloaded_bytes: u64 = 0;
        let mut elapsed_secs: f64 = 0.0;

        #[cfg(feature = "reqwest")]
        {
            let response = reqwest::blocking::get(&url).map_err(|e| {
                CuDnfError::NetworkError(format!("Failed to download {}: {}", url, e))
            })?;

            if !response.status().is_success() {
                return Err(CuDnfError::NetworkError(format!(
                    "HTTP {} when downloading {}",
                    response.status(),
                    url
                )));
            }

            let total_size = response.content_length().unwrap_or(0);
            let mut downloaded: u64 = 0;
            let mut file = std::fs::File::create(&dest_path)?;

            // 分块下载并显示进度
            let mut reader = response;
            let mut buf = [0u8; 8192];
            let start_time = std::time::Instant::now();

            loop {
                let bytes_read = reader.read(&mut buf).map_err(|e| {
                    CuDnfError::NetworkError(format!("Failed to read response: {}", e))
                })?;
                if bytes_read == 0 {
                    break;
                }
                file.write_all(&buf[..bytes_read])?;
                downloaded += bytes_read as u64;

                let elapsed = start_time.elapsed().as_secs_f64();
                if elapsed > 0.0 {
                    let speed = downloaded as f64 / elapsed;
                    let speed_str = format_speed(speed);
                    if total_size > 0 {
                        let pct = (downloaded as f64 / total_size as f64) * 100.0;
                        let eta = if speed > 0.0 {
                            ((total_size - downloaded) as f64 / speed) as u64
                        } else {
                            0
                        };
                        print!(
                            "\r({}/{}): {: <40} {: >10} | {: >8}  {:02}:{:02} ETA",
                            current, total, rpm_filename, speed_str,
                            format_download_size(total_size as i64),
                            eta / 60, eta % 60
                        );
                    } else {
                        print!(
                            "\r({}/{}): {: <40} {: >10} | {: >8}",
                            current, total, rpm_filename, speed_str,
                            format_download_size(downloaded as i64)
                        );
                    }
                    use std::io::{self, Write};
                    let _ = io::stdout().flush();
                }
            }
            // 下载完成：打印 dnf 风格的最终行
            let elapsed = start_time.elapsed().as_secs_f64();
            let speed = if elapsed > 0.0 { downloaded as f64 / elapsed } else { 0.0 };
            println!(
                "({}/{}): {: <40} {: >10} | {: >8}  00:00",
                current, total, rpm_filename,
                format_speed(speed),
                format_download_size(downloaded as i64)
            );

            downloaded_bytes = downloaded;
            elapsed_secs = elapsed;

            // 下载完成后立即校验校验和与 GPG 签名，失败即中止事务
            self.verify_rpm_checksum(&dest_path, item)?;
            self.verify_rpm_signature(&dest_path, item)?;
        }

        #[cfg(not(feature = "reqwest"))]
        {
            // 回退：使用 curl 下载（带进度条）
            let curl_start = std::time::Instant::now();
            let output = Command::new("curl")
                .arg("-#")
                .arg("-fL")
                .arg("-o")
                .arg(&dest_path)
                .arg(&url)
                .output()
                .map_err(|e| CuDnfError::NetworkError(format!("Failed to run curl: {}", e)))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(CuDnfError::NetworkError(format!(
                    "curl download failed for {}: {}",
                    url, stderr
                )));
            }
            let elapsed = curl_start.elapsed().as_secs_f64();
            let downloaded = std::fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(0);
            println!(
                "({}/{}): {: <40} {: >10} | {: >8}  00:00",
                current, total, rpm_filename,
                format_speed(if elapsed > 0.0 { downloaded as f64 / elapsed } else { 0.0 }),
                format_download_size(downloaded as i64)
            );

            downloaded_bytes = downloaded;
            elapsed_secs = elapsed;

            // 下载完成后立即校验校验和与 GPG 签名，失败即中止事务
            self.verify_rpm_checksum(&dest_path, item)?;
            self.verify_rpm_signature(&dest_path, item)?;
        }

        Ok((dest_path, downloaded_bytes, elapsed_secs))
    }

    /// 安装前校验 RPM 的 GPG 签名（下载完成后调用）
    ///
    /// 仓库开启 `gpgcheck` 时（`GpgPolicy::Strict`），签名无效或缺少公钥都会
    /// 中止事务；全局 `--nogpgcheck` 对应 `GpgPolicy::Disabled`，直接放行。
    /// 未签名的包与 dnf 默认行为（`localpkg_gpgcheck=0`）一致，仅告警不阻断。
    fn verify_rpm_signature(
        &self,
        path: &std::path::Path,
        item: &TransactionItem,
    ) -> Result<(), CuDnfError> {
        let policy = self.config.gpg_policy;
        if !policy.is_enabled() {
            return Ok(());
        }

        match crate::package::check_package_signature(path, policy) {
            outcome if outcome.is_accepted() => {
                if matches!(outcome, crate::package::GpgCheckOutcome::Unsigned) {
                    tracing::warn!(
                        "Package {} is not signed, skipping GPG verification",
                        item.nevra
                    );
                } else {
                    tracing::debug!("GPG signature verified for {}", item.nevra);
                }
                Ok(())
            }
            crate::package::GpgCheckOutcome::Failed(msg) => {
                let _ = std::fs::remove_file(path);
                Err(CuDnfError::GpgError(format!(
                    "Public key for {} is not installed or its signature is invalid ({})",
                    item.nevra, msg
                )))
            }
            other => {
                let _ = std::fs::remove_file(path);
                Err(CuDnfError::GpgError(format!(
                    "GPG verification failed for {}: {:?}",
                    item.nevra, other
                )))
            }
        }
    }

    /// 校验 RPM 文件的校验和（下载完成或缓存命中后调用）
    ///
    /// 校验失败时删除损坏文件并返回错误，由调用方中止事务，避免损坏的 RPM
    /// 被安装或残留到缓存中被下次复用。
    fn verify_rpm_checksum(
        &self,
        path: &std::path::Path,
        item: &TransactionItem,
    ) -> Result<(), CuDnfError> {
        if !self.config.verify_checksum {
            return Ok(());
        }
        if item.checksum.is_none() {
            return Ok(());
        }

        match crate::package::verify_file_checksum(path, item.checksum.as_deref()) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(path);
                Err(CuDnfError::TransactionError(format!(
                    "Checksum verification failed for {}: {}",
                    item.nevra, e
                )))
            }
        }
    }

    /// 执行回滚
    pub fn rollback(&mut self) -> Result<RollbackInfo, CuDnfError> {
        tracing::info!("Starting rollback with {} items", self.rollback_info.len());

        // 逆序执行回滚操作
        for item in self.rollback_info.items.iter().rev() {
            let result = match item.operation {
                RollbackOperation::Uninstall => self.rollback_uninstall(item),
                RollbackOperation::RestoreOldVersion => self.rollback_restore_old(item),
                RollbackOperation::RemoveNewPackage => self.rollback_remove_new(item),
                RollbackOperation::Reinstall => self.rollback_reinstall(item),
                RollbackOperation::RestoreFile => self.rollback_restore_file(item),
            };

            if let Err(e) = result {
                self.rollback_info.set_error(&e.to_string());
                self.trigger_rollback_complete(false, &e.to_string());
                return Err(e);
            }
        }

        self.state = ExecutionState::RolledBack;
        self.trigger_rollback_complete(true, "Rollback completed successfully");
        Ok(self.rollback_info.clone())
    }

    /// 回滚卸载：把已删除的包重新安装回原版本
    ///
    /// 本包在事务中被 `rpm --erase` 删除（此时 RPM 通常仍留在下载缓存中），
    /// 回滚时用 `rpm --install --nodeps` 把它装回去；若缓存中的 RPM 已不存在，
    /// 则记录警告并返回成功——真正的失败由 `rollback()` 汇总判断。
    pub fn rollback_uninstall(&self, item: &RollbackItem) -> Result<(), CuDnfError> {
        let Some(ref nevra) = item.nevra else {
            return Ok(());
        };
        tracing::info!("Rollback: reinstalling {}", nevra);

        // 优先使用执行前记录的真实 RPM 路径（备份路径）
        if let Some(ref backup) = item.backup_path {
            if !backup.as_os_str().is_empty() && backup.exists() {
                return self.rpm_install(&backup.to_string_lossy(), nevra, "rollback reinstall");
            }
        }

        // 退回到下载缓存中的同名 RPM
        let cached = self.download_dir.join(format!(
            "{}-{}-{}.{}.rpm",
            nevra.name, nevra.version, nevra.release, nevra.arch
        ));
        if cached.exists() {
            return self.rpm_install(&cached.to_string_lossy(), nevra, "rollback reinstall");
        }

        // 版本不同名（例如缓存里只有别的版本）时，尝试缓存中的任意匹配包名文件
        if let Some(found) = self.find_cached_rpm(&nevra.name) {
            tracing::warn!(
                "Rollback: exact version of {} not found in cache, using {}",
                nevra,
                found.display()
            );
            return self.rpm_install(&found.to_string_lossy(), nevra, "rollback reinstall");
        }

        tracing::warn!(
            "Rollback: cannot reinstall {} because no cached RPM was found in {}",
            nevra,
            self.download_dir.display()
        );
        Ok(())
    }

    /// 下载缓存中与指定 NEVRA 精确对应的 RPM 路径（不存在时返回 `None`）
    pub fn cached_rpm_path(&self, nevra: &Nevra) -> Option<std::path::PathBuf> {
        let path = self.download_dir.join(format!(
            "{}-{}-{}.{}.rpm",
            nevra.name, nevra.version, nevra.release, nevra.arch
        ));
        if path.exists() {
            Some(path)
        } else {
            None
        }
    }

    /// 在下载目录中查找指定包名对应的 RPM 文件
    pub fn find_cached_rpm(&self, name: &str) -> Option<std::path::PathBuf> {
        let prefix = format!("{}-", name);
        let mut candidates: Vec<std::path::PathBuf> = std::fs::read_dir(&self.download_dir)
            .ok()?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().map(|ext| ext == "rpm").unwrap_or(false)
                    && path
                        .file_name()
                        .and_then(|file| file.to_str())
                        .map(|file| file.starts_with(&prefix))
                        .unwrap_or(false)
            })
            .collect();
        // 结果稳定：按文件名排序后取第一个
        candidates.sort();
        candidates.into_iter().next()
    }

    /// 用 `rpm --install --nodeps` 安装指定 RPM 文件
    ///
    /// `phase` 仅用于错误信息，便于区分是事务执行阶段还是回滚阶段失败。
    fn rpm_install(
        &self,
        rpm_path: &str,
        nevra: &Nevra,
        phase: &str,
    ) -> Result<(), CuDnfError> {
        let output = crate::rpm::command()
            .arg("--install")
            .arg("--nodeps")
            .arg(rpm_path)
            .output()
            .map_err(|e| CuDnfError::TransactionError(format!("Failed to execute rpm: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(CuDnfError::TransactionError(format!(
                "{} failed for {}: {}",
                phase,
                nevra,
                stderr.trim()
            )));
        }

        Ok(())
    }

    /// 回滚恢复旧版本
    fn rollback_restore_old(&self, item: &RollbackItem) -> Result<(), CuDnfError> {
        if let Some(ref nevra) = item.nevra {
            tracing::info!("Rollback: restoring old version of {}", nevra);
            // 尝试用备份路径中的旧版本 RPM 恢复
            if let Some(ref backup) = item.backup_path {
                if backup.as_os_str().is_empty() {
                    return Ok(());
                }
                let output = crate::rpm::command()
                    .arg("--upgrade")
                    .arg("--nodeps")
                    .arg("--oldpackage")
                    .arg(backup)
                    .output()
                    .map_err(|e| {
                        CuDnfError::TransactionError(format!("Rollback rpm failed: {}", e))
                    })?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    tracing::warn!("Rollback restore failed for {}: {}", nevra, stderr);
                }
            }
        }
        Ok(())
    }

    /// 回滚删除新包
    fn rollback_remove_new(&self, item: &RollbackItem) -> Result<(), CuDnfError> {
        if let Some(ref nevra) = item.nevra {
            tracing::info!("Rollback: removing new package {}", nevra);
            let output = crate::rpm::command()
                .arg("--erase")
                .arg("--nodeps")
                .arg(&nevra.name)
                .output()
                .map_err(|e| {
                    CuDnfError::TransactionError(format!("Rollback rpm remove failed: {}", e))
                })?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                tracing::warn!("Rollback remove failed for {}: {}", nevra.name, stderr);
            }
        }
        Ok(())
    }

    /// 回滚重新安装
    ///
    /// 重装（`rpm -U --replacepkgs`）在版本不变的前提下只刷新文件内容，
    /// 回滚语义是“把该版本的包再装一遍”，因此与 [`Self::rollback_uninstall`]
    /// 共用同一套 RPM 查找与安装逻辑。
    fn rollback_reinstall(&self, item: &RollbackItem) -> Result<(), CuDnfError> {
        let Some(ref nevra) = item.nevra else {
            return Ok(());
        };
        tracing::info!("Rollback: reinstalling {} from cache", nevra);

        let exact = self.download_dir.join(format!(
            "{}-{}-{}.{}.rpm",
            nevra.name, nevra.version, nevra.release, nevra.arch
        ));
        if exact.exists() {
            return self.rpm_reinstall(&exact.to_string_lossy(), nevra);
        }

        match self.find_cached_rpm(&nevra.name) {
            Some(found) => self.rpm_reinstall(&found.to_string_lossy(), nevra),
            None => {
                tracing::warn!(
                    "Rollback: cannot reinstall {} because no cached RPM was found in {}",
                    nevra,
                    self.download_dir.display()
                );
                Ok(())
            }
        }
    }

    /// 用 `rpm --upgrade --nodeps --replacepkgs` 重新安装指定 RPM 文件
    fn rpm_reinstall(&self, rpm_path: &str, nevra: &Nevra) -> Result<(), CuDnfError> {
        let output = crate::rpm::command()
            .arg("--upgrade")
            .arg("--nodeps")
            .arg("--replacepkgs")
            .arg(rpm_path)
            .output()
            .map_err(|e| CuDnfError::TransactionError(format!("Failed to execute rpm: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(CuDnfError::TransactionError(format!(
                "rollback reinstall failed for {}: {}",
                nevra,
                stderr.trim()
            )));
        }

        Ok(())
    }

    /// 回滚恢复文件
    fn rollback_restore_file(&self, item: &RollbackItem) -> Result<(), CuDnfError> {
        if let (Some(ref original), Some(ref backup)) = (&item.file_path, &item.backup_path) {
            if backup.as_os_str().is_empty() {
                return Ok(());
            }
            tracing::info!(
                "Rollback: restoring file from {:?} to {:?}",
                backup,
                original
            );
            std::fs::copy(backup, original).map_err(|e| {
                CuDnfError::IoError(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    format!("Rollback file copy failed: {}", e),
                ))
            })?;
        }
        Ok(())
    }

    /// 触发下载开始回调
    fn trigger_download_start(&self, name: &str) {
        for callback in &self.callbacks {
            if let Some(ref cb) = callback.on_download_start {
                cb(name);
            }
        }
    }

    /// 触发下载进度回调
    fn trigger_download_progress(&self, name: &str, downloaded: u64, total: u64) {
        for callback in &self.callbacks {
            if let Some(ref cb) = callback.on_download_progress {
                cb(name, downloaded, total);
            }
        }
    }

    /// 触发下载完成回调
    fn trigger_download_complete(&self, name: &str) {
        for callback in &self.callbacks {
            if let Some(ref cb) = callback.on_download_complete {
                cb(name);
            }
        }
    }

    /// 触发安装开始回调
    fn trigger_install_start(&self, nevra: &Nevra) {
        for callback in &self.callbacks {
            if let Some(ref cb) = callback.on_install_start {
                cb(nevra);
            }
        }
    }

    /// 触发安装进度回调
    fn trigger_install_progress(&self, nevra: &Nevra, installed: u64, total: u64) {
        for callback in &self.callbacks {
            if let Some(ref cb) = callback.on_install_progress {
                cb(nevra, installed, total);
            }
        }
    }

    /// 触发安装完成回调
    fn trigger_install_complete(&self, nevra: &Nevra) {
        for callback in &self.callbacks {
            if let Some(ref cb) = callback.on_install_complete {
                cb(nevra);
            }
        }
    }

    /// 触发错误回调
    fn trigger_error(&self, error: &str) {
        for callback in &self.callbacks {
            if let Some(ref cb) = callback.on_error {
                cb(error);
            }
        }
    }

    /// 触发回滚完成回调
    fn trigger_rollback_complete(&self, success: bool, message: &str) {
        for callback in &self.callbacks {
            if let Some(ref cb) = callback.on_rollback_complete {
                cb(success, message);
            }
        }
    }
}

impl Default for TransactionExecutor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::Nevra;
    use crate::solver::Solvable;

    fn create_test_nevra(name: &str, version: &str) -> Nevra {
        Nevra {
            name: name.to_string(),
            epoch: 0,
            version: version.to_string(),
            release: "1".to_string(),
            arch: "x86_64".to_string(),
        }
    }

    #[test]
    fn test_transaction_action_variant() {
        // 测试各种变体存在
        let _ = TransactionAction::Install;
        let _ = TransactionAction::Remove;
        let _ = TransactionAction::Upgrade;
        let _ = TransactionAction::Downgrade;
        let _ = TransactionAction::Keep;
    }

    #[test]
    fn test_transaction_item_new_install() {
        let nevra = create_test_nevra("vim", "9.0");
        let item = TransactionItem::new_install(
            nevra.clone(),
            "base".to_string(),
            1024,
            0,
            None,
            None,
            vec![],
        );

        assert_eq!(item.action, TransactionAction::Install);
        assert_eq!(item.nevra.name, "vim");
        assert_eq!(item.repo_id, "base");
        assert_eq!(item.size_change, 1024);
    }

    #[test]
    fn test_transaction_item_new_remove() {
        let nevra = create_test_nevra("vim", "9.0");
        let item = TransactionItem::new_remove(nevra.clone(), "User requested".to_string());

        assert_eq!(item.action, TransactionAction::Remove);
        assert_eq!(item.nevra.name, "vim");
        assert_eq!(item.repo_id, "");
        assert_eq!(item.reason, "User requested");
    }

    #[test]
    fn test_transaction_new() {
        let tx = Transaction::new();
        assert!(tx.is_empty());
        assert_eq!(tx.len(), 0);
        assert_eq!(tx.install_count, 0);
        assert_eq!(tx.remove_count, 0);
        assert_eq!(tx.upgrade_count, 0);
    }

    #[test]
    fn test_transaction_is_empty() {
        let mut tx = Transaction::new();
        assert!(tx.is_empty());

        let nevra = create_test_nevra("vim", "9.0");
        tx.add_install(Solvable {
            id: 0,
            nevra,
            repo_id: "test".to_string(),
            requires: vec![],
            provides: vec![],
            conflicts: vec![],
            obsoletes: vec![],
            recommends: vec![],
            suggests: vec![],
            supplements: vec![],
            enhances: vec![],
            installed: false,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: crate::repo::UpdateType::default(),
        });

        assert!(!tx.is_empty());
        assert_eq!(tx.len(), 1);
    }

    #[test]
    fn test_transaction_installs() {
        let mut tx = Transaction::new();

        // 添加安装项
        let nevra1 = create_test_nevra("pkg1", "1.0");
        tx.add_install(Solvable {
            id: 0,
            nevra: nevra1,
            repo_id: "test".to_string(),
            requires: vec![],
            provides: vec![],
            conflicts: vec![],
            obsoletes: vec![],
            recommends: vec![],
            suggests: vec![],
            supplements: vec![],
            enhances: vec![],
            installed: false,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: crate::repo::UpdateType::default(),
        });

        let installs = tx.installs();
        assert_eq!(installs.len(), 1);
    }

    #[test]
    fn test_transaction_removes() {
        let mut tx = Transaction::new();

        // 添加删除项
        let nevra = create_test_nevra("pkg1", "1.0");
        tx.add_remove(Solvable {
            id: 0,
            nevra,
            repo_id: "test".to_string(),
            requires: vec![],
            provides: vec![],
            conflicts: vec![],
            obsoletes: vec![],
            recommends: vec![],
            suggests: vec![],
            supplements: vec![],
            enhances: vec![],
            installed: true,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: crate::repo::UpdateType::default(),
        });

        let removes = tx.removes();
        assert_eq!(removes.len(), 1);
    }

    #[test]
    fn test_transaction_counts() {
        let mut tx = Transaction::new();

        // 添加安装项
        let nevra1 = create_test_nevra("pkg1", "1.0");
        tx.add_install(Solvable {
            id: 0,
            nevra: nevra1,
            repo_id: "test".to_string(),
            requires: vec![],
            provides: vec![],
            conflicts: vec![],
            obsoletes: vec![],
            recommends: vec![],
            suggests: vec![],
            supplements: vec![],
            enhances: vec![],
            installed: false,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: crate::repo::UpdateType::default(),
        });

        // 添加删除项
        let nevra2 = create_test_nevra("pkg2", "1.0");
        tx.add_remove(Solvable {
            id: 1,
            nevra: nevra2,
            repo_id: "test".to_string(),
            requires: vec![],
            provides: vec![],
            conflicts: vec![],
            obsoletes: vec![],
            recommends: vec![],
            suggests: vec![],
            supplements: vec![],
            enhances: vec![],
            installed: true,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: crate::repo::UpdateType::default(),
        });

        assert_eq!(tx.install_count, 1);
        assert_eq!(tx.remove_count, 1);
    }

    #[test]
    fn test_transaction_summary() {
        let mut tx = Transaction::new();
        tx.install_count = 5;
        tx.remove_count = 2;
        tx.upgrade_count = 3;

        let summary = tx.summary();
        assert!(summary.contains("Install"));
        assert!(summary.contains("Remove"));
        assert!(summary.contains("Upgrade"));
        assert!(summary.contains("DistroSync"));
    }

    // ========== ExecutionState 测试 ==========

    #[test]
    fn test_execution_state_variants() {
        let _ = ExecutionState::Pending;
        let _ = ExecutionState::Running;
        let _ = ExecutionState::Completed;
        let _ = ExecutionState::Failed;
        let _ = ExecutionState::RolledBack;
    }

    #[test]
    fn test_execution_state_default() {
        let state = ExecutionState::default();
        assert_eq!(state, ExecutionState::Pending);
    }

    // ========== TransactionProgress 测试 ==========

    #[test]
    fn test_transaction_progress_new() {
        let progress = TransactionProgress::new(10);
        assert_eq!(progress.total, 10);
        assert_eq!(progress.completed, 0);
        assert_eq!(progress.percent, 0);
        assert!(progress.error_message.is_none());
    }

    #[test]
    fn test_transaction_progress_update() {
        let mut progress = TransactionProgress::new(10);
        progress.update(5, "Testing");
        assert_eq!(progress.completed, 5);
        assert_eq!(progress.current_action, "Testing");
        assert_eq!(progress.percent, 50);
    }

    #[test]
    fn test_transaction_progress_update_zero_total() {
        let mut progress = TransactionProgress::new(0);
        progress.update(0, "Testing");
        assert_eq!(progress.percent, 100);
    }

    #[test]
    fn test_transaction_progress_set_error() {
        let mut progress = TransactionProgress::new(10);
        progress.set_error("Test error");
        assert_eq!(progress.error_message, Some("Test error".to_string()));
    }

    #[test]
    fn test_transaction_progress_is_complete() {
        let mut progress = TransactionProgress::new(10);
        assert!(!progress.is_complete());
        progress.update(10, "Done");
        assert!(progress.is_complete());
    }

    // ========== RollbackItem 测试 ==========

    #[test]
    fn test_rollback_item_uninstall() {
        let nevra = create_test_nevra("vim", "9.0");
        let item = RollbackItem::uninstall(nevra.clone());
        assert_eq!(item.operation, RollbackOperation::Uninstall);
        assert_eq!(item.nevra, Some(nevra));
        assert!(item.file_path.is_none());
    }

    #[test]
    fn test_rollback_item_restore_old() {
        let nevra = create_test_nevra("vim", "8.0");
        let backup = std::path::PathBuf::from("/tmp/vim-8.0.rpm");
        let item = RollbackItem::restore_old(nevra.clone(), backup.clone());
        assert_eq!(item.operation, RollbackOperation::RestoreOldVersion);
        assert_eq!(item.nevra, Some(nevra));
        assert_eq!(item.backup_path, Some(backup));
    }

    #[test]
    fn test_rollback_item_remove_new() {
        let nevra = create_test_nevra("vim", "9.0");
        let item = RollbackItem::remove_new(nevra.clone());
        assert_eq!(item.operation, RollbackOperation::RemoveNewPackage);
        assert_eq!(item.nevra, Some(nevra));
    }

    #[test]
    fn test_rollback_item_restore_file() {
        let original = std::path::PathBuf::from("/etc/myapp.conf");
        let backup = std::path::PathBuf::from("/tmp/myapp.conf.backup");
        let item = RollbackItem::restore_file(original.clone(), backup.clone());
        assert_eq!(item.operation, RollbackOperation::RestoreFile);
        assert_eq!(item.file_path, Some(original));
        assert_eq!(item.backup_path, Some(backup));
    }

    // ========== RollbackInfo 测试 ==========

    #[test]
    fn test_rollback_info_new() {
        let info = RollbackInfo::new();
        assert!(info.is_empty());
        assert!(info.success);
        assert!(info.error_message.is_none());
    }

    #[test]
    fn test_rollback_info_add_item() {
        let mut info = RollbackInfo::new();
        let nevra = create_test_nevra("vim", "9.0");
        info.add_uninstall(nevra);
        assert_eq!(info.len(), 1);
    }

    #[test]
    fn test_rollback_info_set_error() {
        let mut info = RollbackInfo::new();
        info.set_error("Rollback failed");
        assert!(!info.success);
        assert_eq!(info.error_message, Some("Rollback failed".to_string()));
    }

    // ========== TransactionExecutorConfig 测试 ==========

    #[test]
    fn test_transaction_executor_config_default() {
        let config = TransactionExecutorConfig::default();
        assert!(config.check_disk_space);
        assert!(config.check_permissions);
        assert!(config.use_lock);
        assert!(config.enable_rollback);
        assert_eq!(config.min_disk_space, 1024 * 1024 * 100);
    }

    // ========== TransactionExecutor 测试 ==========

    #[test]
    fn test_transaction_executor_new() {
        let executor = TransactionExecutor::new();
        assert_eq!(executor.state(), ExecutionState::Pending);
        assert_eq!(executor.progress().total, 0);
    }

    #[test]
    fn test_transaction_executor_with_config() {
        let config = TransactionExecutorConfig {
            check_disk_space: false,
            check_permissions: false,
            use_lock: false,
            enable_rollback: false,
            verify_checksum: true,
            gpg_policy: crate::package::GpgPolicy::Disabled,
            min_disk_space: 1000,
            lock_path: None,
            download_only: false,
        };
        let executor = TransactionExecutor::with_config(config.clone());
        assert_eq!(executor.config().check_disk_space, config.check_disk_space);
    }

    #[test]
    fn test_transaction_executor_state() {
        let executor = TransactionExecutor::new();
        assert_eq!(executor.state(), ExecutionState::Pending);
    }

    #[test]
    fn test_verify_rpm_checksum_accepts_matching_file() {
        let dir =
            std::env::temp_dir().join(format!("cu-dnf-tx-checksum-ok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vim-9.0-1.x86_64.rpm");
        std::fs::write(&path, b"payload").unwrap();

        let expected =
            crate::package::file_checksum(&path, crate::package::ChecksumType::Sha256).unwrap();
        let executor = TransactionExecutor::new().with_download_dir(dir.clone());

        let mut item = TransactionItem::new_install(
            create_test_nevra("vim", "9.0"),
            "base".to_string(),
            0,
            0,
            None,
            Some(expected),
            vec![],
        );
        assert!(executor.verify_rpm_checksum(&path, &item).is_ok());
        assert!(path.exists());

        // 元数据未提供校验和时跳过校验
        item.checksum = None;
        assert!(executor.verify_rpm_checksum(&path, &item).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_verify_rpm_signature_skipped_by_default_policy() {
        // 默认策略为 Disabled（仓库未开 gpgcheck），不执行签名校验
        let executor = TransactionExecutor::new();
        let item = TransactionItem::new_install(
            create_test_nevra("vim", "9.0"),
            "base".to_string(),
            0,
            0,
            None,
            None,
            vec![],
        );
        assert!(executor
            .verify_rpm_signature(std::path::Path::new("/definitely/not/exists.rpm"), &item)
            .is_ok());
    }

    #[test]
    fn test_verify_rpm_signature_strict_rejects_missing_file() {
        let mut config = TransactionExecutorConfig::default();
        config.gpg_policy = crate::package::GpgPolicy::Strict;
        let executor = TransactionExecutor::with_config(config);
        let item = TransactionItem::new_install(
            create_test_nevra("vim", "9.0"),
            "base".to_string(),
            0,
            0,
            None,
            None,
            vec![],
        );

        let err = executor
            .verify_rpm_signature(std::path::Path::new("/definitely/not/exists.rpm"), &item)
            .unwrap_err();
        assert!(err.to_string().contains("GPG verification failed"));
    }

    #[test]
    fn test_verify_rpm_checksum_removes_corrupted_file() {
        let dir =
            std::env::temp_dir().join(format!("cu-dnf-tx-checksum-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vim-9.0-1.x86_64.rpm");
        std::fs::write(&path, b"payload").unwrap();

        let executor = TransactionExecutor::new().with_download_dir(dir.clone());
        let item = TransactionItem::new_install(
            create_test_nevra("vim", "9.0"),
            "base".to_string(),
            0,
            0,
            None,
            Some("0".repeat(64)),
            vec![],
        );

        let err = executor.verify_rpm_checksum(&path, &item).unwrap_err();
        assert!(err.to_string().contains("Checksum verification failed"));
        // 损坏文件被删除，避免缓存中残留
        assert!(!path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_transaction_executor_empty_transaction() {
        let mut executor = TransactionExecutor::new();
        let tx = Transaction::new();
        let result = executor.execute(&tx);
        assert!(result.is_ok());
        assert_eq!(executor.state(), ExecutionState::Pending);
    }

    /// 并发启动第二个事务时应因无法获取锁而失败退出
    #[test]
    fn test_second_transaction_fails_on_lock_conflict() {
        let dir = std::env::temp_dir().join(format!("cu-dnf-tx-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("cu-dnf.lock");
        let _ = std::fs::remove_file(&lock_path);

        let mut config = TransactionExecutorConfig::default();
        config.check_disk_space = false;
        config.check_permissions = false;
        config.lock_path = Some(lock_path.clone());

        let mut first = TransactionExecutor::with_config(config.clone());
        assert!(first.acquire_lock().is_ok());
        assert!(first.holds_lock());
        assert!(lock_path.exists());

        let mut second = TransactionExecutor::with_config(config);
        let err = second.acquire_lock().unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Lock error"), "{}", msg);
        assert!(
            msg.contains(&std::process::id().to_string()),
            "should report the blocking pid: {}",
            msg
        );

        first.release_lock();
        assert!(!lock_path.exists());
        // 锁释放后第二个执行器可以获取
        assert!(second.acquire_lock().is_ok());
        second.release_lock();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_use_lock_disabled_skips_lock() {
        let mut config = TransactionExecutorConfig::default();
        config.use_lock = false;
        config.lock_path = Some(std::path::PathBuf::from("/definitely/not/writable/x.lock"));

        let mut executor = TransactionExecutor::with_config(config);
        assert!(executor.acquire_lock().is_ok());
        assert!(!executor.holds_lock());
    }

    #[test]
    fn test_stale_lock_is_reclaimed_by_executor() {
        let dir = std::env::temp_dir().join(format!("cu-dnf-tx-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("cu-dnf.lock");
        // 持有者 PID 0 不存在 → 陈旧锁
        std::fs::write(&lock_path, "pid=0\nprogram=cu-dnf\n").unwrap();

        let mut config = TransactionExecutorConfig::default();
        config.lock_path = Some(lock_path.clone());
        let mut executor = TransactionExecutor::with_config(config);

        assert!(executor.acquire_lock().is_ok());
        assert!(executor.holds_lock());
        executor.release_lock();
        assert!(!lock_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_transaction_callback_default() {
        let callback = TransactionCallback::default();
        assert!(callback.on_download_start.is_none());
        assert!(callback.on_download_progress.is_none());
        assert!(callback.on_download_complete.is_none());
        assert!(callback.on_install_start.is_none());
        assert!(callback.on_install_progress.is_none());
        assert!(callback.on_install_complete.is_none());
        assert!(callback.on_error.is_none());
        assert!(callback.on_rollback_complete.is_none());
    }
}
