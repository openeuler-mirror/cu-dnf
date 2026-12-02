//! Metadata parsing for repomd.xml and primary.xml

use crate::error::{CuDnfError, Result};
use crate::repo::repository::MetadataLocation;
use crate::repo::repository::MetadataType;
use quick_xml::events::Event;
use quick_xml::Reader;
use std::fmt;
use std::io::Cursor;

/// repomd.xml 解析器
pub struct MetadataParser;

impl MetadataParser {
    /// 解析 repomd.xml
    pub fn parse_repomd(content: &[u8]) -> Result<Vec<MetadataLocation>> {
        let mut locations = Vec::new();
        let mut reader = Reader::from_reader(Cursor::new(content));
        reader.config_mut().trim_text(true);

        let mut buf = Vec::new();
        let mut current_type: Option<MetadataType> = None;
        let mut current_checksum = String::new();
        let mut in_checksum = false;

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => match e.name().as_ref() {
                    b"data" => {
                        current_checksum.clear();
                        if let Some(data_type) = e
                            .attributes()
                            .filter_map(|a| a.ok())
                            .find(|a| a.key.as_ref() == b"type")
                        {
                            let type_str = std::str::from_utf8(&data_type.value).unwrap_or("");
                            current_type = Some(MetadataType::from_str(type_str));
                        }
                    }
                    b"checksum" => in_checksum = true,
                    _ => {}
                },
                Ok(Event::Text(e)) => {
                    if in_checksum {
                        current_checksum
                            .push_str(std::str::from_utf8(&e).unwrap_or("").trim());
                    }
                }
                Ok(Event::Empty(e)) => {
                    if e.name().as_ref() == b"location" {
                        if let Some(ref meta_type) = current_type {
                            if let Some(href) = e
                                .attributes()
                                .filter_map(|a| a.ok())
                                .find(|a| a.key.as_ref() == b"href")
                            {
                                let href_str = std::str::from_utf8(&href.value).unwrap_or("");
                                locations.push(MetadataLocation {
                                    kind: *meta_type,
                                    path: href_str.to_string(),
                                    checksum: current_checksum.clone(),
                                });
                            }
                        }
                    }
                }
                Ok(Event::End(e)) => match e.name().as_ref() {
                    b"checksum" => in_checksum = false,
                    b"data" => current_type = None,
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(e) => return Err(CuDnfError::RepoError(format!("XML parse error: {}", e))),
                _ => {}
            }
            buf.clear();
        }

        Ok(locations)
    }

    /// 获取指定类型的元数据位置
    pub fn get_location(
        locations: &[MetadataLocation],
        kind: MetadataType,
    ) -> Option<&MetadataLocation> {
        locations.iter().find(|l| l.kind == kind)
    }

    /// 解析 primary.xml.gz
    pub fn parse_primary(content: &[u8]) -> Result<Vec<PackageInfo>> {
        /// RPM 依赖段落类型（<format> 内的子标签）
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum RpmDepSection {
            Requires,
            Provides,
            Conflicts,
            Obsoletes,
        }
        let mut packages = Vec::new();
        let mut reader = Reader::from_reader(Cursor::new(content));
        reader.config_mut().trim_text(true);

        let mut buf = Vec::new();
        let mut current_package: Option<PackageInfoBuilder> = None;
        let mut current_text = String::new();
        let mut in_checksum = false;
        let mut in_format = false;
        let mut current_rpm_section: Option<RpmDepSection> = None;

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => {
                    if e.name().as_ref() == b"package" {
                        if let Some(pkg_type) = e
                            .attributes()
                            .filter_map(|a| a.ok())
                            .find(|a| a.key.as_ref() == b"type")
                        {
                            let type_str = std::str::from_utf8(&pkg_type.value).unwrap_or("");
                            if type_str == "rpm" {
                                current_package = Some(PackageInfoBuilder::default());
                            }
                        }
                    } else if e.name().as_ref() == b"format" {
                        in_format = true;
                    } else if in_format {
                        // 跟踪 <format> 内部的 rpm: 依赖段落
                        let name = e.name();
                        let tag = name.as_ref();
                        if tag == b"rpm:requires" || tag == b"requires" {
                            current_rpm_section = Some(RpmDepSection::Requires);
                        } else if tag == b"rpm:provides" || tag == b"provides" {
                            current_rpm_section = Some(RpmDepSection::Provides);
                        } else if tag == b"rpm:conflicts" || tag == b"conflicts" {
                            current_rpm_section = Some(RpmDepSection::Conflicts);
                        } else if tag == b"rpm:obsoletes" || tag == b"obsoletes" {
                            current_rpm_section = Some(RpmDepSection::Obsoletes);
                        }
                    } else if e.name().as_ref() == b"checksum" {
                        // 检查是否有 pkgid="YES" 属性
                        let has_pkgid = e
                            .attributes()
                            .any(|a| a.map(|attr| attr.key.as_ref() == b"pkgid").unwrap_or(false));
                        in_checksum = has_pkgid;
                    }
                }
                Ok(Event::Text(e)) => {
                    current_text = e.unescape().unwrap_or_default().to_string();
                }
                Ok(Event::End(e)) => {
                    let tag_name = String::from_utf8_lossy(e.name().as_ref()).to_string();

                    if let Some(ref mut pkg) = current_package {
                        match tag_name.as_str() {
                            "name" => pkg.name = current_text.clone(),
                            "summary" => pkg.summary = current_text.clone(),
                            "description" => pkg.description = current_text.clone(),
                            "url" => pkg.url = current_text.clone(),
                            "license" => pkg.license = current_text.clone(),
                            "vendor" => pkg.vendor = current_text.clone(),
                            "group" => pkg.group = current_text.clone(),
                            // primary.xml 里该标签带 rpm 命名空间前缀（`<rpm:sourcerpm>`）
                            "sourcerpm" | "rpm:sourcerpm" => {
                                pkg.sourcerpm = Some(current_text.clone())
                            }
                            "buildhost" => pkg.buildhost = Some(current_text.clone()),
                            "arch" => pkg.arch = current_text.clone(),
                            "checksum" => {
                                if in_checksum {
                                    pkg.checksum = current_text.clone();
                                }
                            }
                            _ => {}
                        }
                    }

                    if tag_name == "package" {
                        if let Some(builder) = current_package.take() {
                            if let Some(pkg) = builder.build() {
                                packages.push(pkg);
                            }
                        }
                        in_format = false;
                        current_rpm_section = None;
                    }

                    if tag_name == "checksum" {
                        in_checksum = false;
                    }

                    // 退出 format 段落时清理状态
                    if tag_name == "format" {
                        in_format = false;
                        current_rpm_section = None;
                    }

                    // 退出 rpm: 依赖段落时清理状态
                    if tag_name == "rpm:requires"
                        || tag_name == "requires"
                        || tag_name == "rpm:provides"
                        || tag_name == "provides"
                        || tag_name == "rpm:conflicts"
                        || tag_name == "conflicts"
                        || tag_name == "rpm:obsoletes"
                        || tag_name == "obsoletes"
                    {
                        current_rpm_section = None;
                    }

                    current_text.clear();
                }
                Ok(Event::Empty(e)) => {
                    // 自闭合标签处理
                    if e.name().as_ref() == b"version" {
                        if let Some(ref mut pkg) = current_package {
                            if let Some(epoch) = e
                                .attributes()
                                .filter_map(|a| a.ok())
                                .find(|a| a.key.as_ref() == b"epoch")
                            {
                                let epoch_str =
                                    String::from_utf8(epoch.value.into_owned()).unwrap_or_default();
                                pkg.epoch = epoch_str.parse().unwrap_or(0);
                            }
                            if let Some(ver) = e
                                .attributes()
                                .filter_map(|a| a.ok())
                                .find(|a| a.key.as_ref() == b"ver")
                            {
                                pkg.version =
                                    String::from_utf8(ver.value.into_owned()).unwrap_or_default();
                            }
                            if let Some(rel) = e
                                .attributes()
                                .filter_map(|a| a.ok())
                                .find(|a| a.key.as_ref() == b"rel")
                            {
                                pkg.release =
                                    String::from_utf8(rel.value.into_owned()).unwrap_or_default();
                            }
                        }
                    } else if e.name().as_ref() == b"size" {
                        if let Some(ref mut pkg) = current_package {
                            if let Some(pkg_size) = e
                                .attributes()
                                .filter_map(|a| a.ok())
                                .find(|a| a.key.as_ref() == b"package")
                            {
                                pkg.size.package = String::from_utf8(pkg_size.value.into_owned())
                                    .ok()
                                    .and_then(|s| s.parse().ok())
                                    .unwrap_or(0);
                            }
                            if let Some(inst_size) = e
                                .attributes()
                                .filter_map(|a| a.ok())
                                .find(|a| a.key.as_ref() == b"installed")
                            {
                                pkg.size.installed =
                                    String::from_utf8(inst_size.value.into_owned())
                                        .ok()
                                        .and_then(|s| s.parse().ok())
                                        .unwrap_or(0);
                            }
                            if let Some(arch_size) = e
                                .attributes()
                                .filter_map(|a| a.ok())
                                .find(|a| a.key.as_ref() == b"archive")
                            {
                                pkg.size.archive = String::from_utf8(arch_size.value.into_owned())
                                    .ok()
                                    .and_then(|s| s.parse().ok())
                                    .unwrap_or(0);
                            }
                        }
                    } else if e.name().as_ref() == b"location" {
                        if let Some(ref mut pkg) = current_package {
                            if let Some(href) = e
                                .attributes()
                                .filter_map(|a| a.ok())
                                .find(|a| a.key.as_ref() == b"href")
                            {
                                pkg.location =
                                    String::from_utf8(href.value.into_owned()).unwrap_or_default();
                            }
                        }
                    } else if in_format
                        && current_rpm_section.is_some()
                        && (e.name().as_ref() == b"rpm:entry" || e.name().as_ref() == b"entry")
                    {
                        // 解析 <rpm:entry name="..." flags="..." epoch="..." ver="..." rel="..."/>
                        if let Some(ref mut pkg) = current_package {
                            let mut entry_name = String::new();
                            let mut entry_flags = String::new();
                            let mut entry_epoch: u32 = 0;
                            let mut entry_version = String::new();
                            let mut entry_release = String::new();

                            for attr in e.attributes().filter_map(|a| a.ok()) {
                                let key = attr.key.as_ref();
                                let val =
                                    String::from_utf8(attr.value.into_owned()).unwrap_or_default();
                                match key {
                                    b"name" => entry_name = val,
                                    b"flags" => entry_flags = val,
                                    b"epoch" => entry_epoch = val.parse().unwrap_or(0),
                                    b"ver" => entry_version = val,
                                    b"rel" => entry_release = val,
                                    _ => {}
                                }
                            }

                            if !entry_name.is_empty() {
                                let dep = Dependency {
                                    name: entry_name,
                                    flags: DepFlags::from_rpm_flags(&entry_flags),
                                    epoch: entry_epoch,
                                    version: entry_version,
                                    release: entry_release,
                                };
                                match current_rpm_section {
                                    Some(RpmDepSection::Requires) => pkg.requires.push(dep),
                                    Some(RpmDepSection::Provides) => pkg.provides.push(dep),
                                    Some(RpmDepSection::Conflicts) => pkg.conflicts.push(dep),
                                    Some(RpmDepSection::Obsoletes) => pkg.obsoletes.push(dep),
                                    None => {}
                                }
                            }
                        }
                    }
                }
                Ok(Event::Eof) => break,
                Err(e) => return Err(CuDnfError::RepoError(format!("XML parse error: {}", e))),
                _ => {}
            }
            buf.clear();
        }

        Ok(packages)
    }

    /// 在 filelists.xml 里找出包含指定文件路径的包
    ///
    /// filelists 解压后有几百 MB，因此这里**流式解析并只保留命中的包**，
    /// 不把整份文件清单驻留在内存里。
    pub fn parse_filelists<R: std::io::BufRead>(
        reader: R,
        wanted: &str,
    ) -> Result<Vec<FilelistMatch>> {
        let mut matches = Vec::new();
        let mut seen = std::collections::HashSet::new();

        Self::parse_filelists_all(reader, |path, m| {
            if path == wanted && seen.insert(m.nevra_key()) {
                matches.push(m.clone());
            }
        })?;

        Ok(matches)
    }

    /// 流式遍历 filelists.xml，对每个文件路径回调一次
    ///
    /// 解压后有几百 MB，因此不保留全量结果，交给调用方决定怎么用
    /// （建索引、或只挑出命中的包）。
    pub fn parse_filelists_all<R, F>(reader: R, mut on_file: F) -> Result<()>
    where
        R: std::io::BufRead,
        F: FnMut(&str, &FilelistMatch),
    {
        let mut reader = Reader::from_reader(reader);
        reader.config_mut().trim_text(true);

        let mut buf = Vec::new();
        let mut text = Vec::new();

        // 当前 <package> 的标识
        let mut current = FilelistMatch {
            name: String::new(),
            epoch: 0,
            version: String::new(),
            release: String::new(),
            arch: String::new(),
        };
        let mut in_file = false;

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => match e.name().as_ref() {
                    b"package" => {
                        current.name.clear();
                        current.arch.clear();
                        current.epoch = 0;
                        current.version.clear();
                        current.release.clear();
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            let value = std::str::from_utf8(&attr.value).unwrap_or("");
                            match attr.key.as_ref() {
                                b"name" => current.name = value.to_string(),
                                b"arch" => current.arch = value.to_string(),
                                _ => {}
                            }
                        }
                    }
                    b"file" => {
                        in_file = true;
                        text.clear();
                    }
                    _ => {}
                },
                Ok(Event::Empty(e)) => {
                    if e.name().as_ref() == b"version" {
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            let value = std::str::from_utf8(&attr.value).unwrap_or("");
                            match attr.key.as_ref() {
                                b"epoch" => current.epoch = value.parse().unwrap_or(0),
                                b"ver" => current.version = value.to_string(),
                                b"rel" => current.release = value.to_string(),
                                _ => {}
                            }
                        }
                    }
                }
                Ok(Event::Text(e)) => {
                    if in_file {
                        text.extend_from_slice(&e);
                    }
                }
                Ok(Event::CData(e)) => {
                    if in_file {
                        text.extend_from_slice(&e);
                    }
                }
                Ok(Event::End(e)) => match e.name().as_ref() {
                    b"file" => {
                        let path = String::from_utf8_lossy(&text).trim().to_string();
                        if !path.is_empty() {
                            on_file(&path, &current);
                        }
                        in_file = false;
                    }
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(e) => return Err(CuDnfError::RepoError(format!("XML parse error: {}", e))),
                _ => {}
            }
            buf.clear();
        }

        Ok(())
    }

    /// 解析 updateinfo.xml.gz
    /// 返回包名到更新类型的映射
    pub fn parse_updateinfo(
        content: &[u8],
    ) -> Result<std::collections::HashMap<String, UpdateType>> {
        let mut update_types: std::collections::HashMap<String, UpdateType> =
            std::collections::HashMap::new();
        let mut reader = Reader::from_reader(Cursor::new(content));
        reader.config_mut().trim_text(true);

        let mut buf = Vec::new();
        let mut current_advisory: Option<String> = None;
        let mut current_type: Option<UpdateType> = None;
        let mut current_packages: Vec<String> = Vec::new();

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => {
                    let name = e.name();
                    let name_str = std::str::from_utf8(name.as_ref()).unwrap_or("");

                    if name_str == "update" {
                        // 获取 advisory 的类型 (security/bugfix/enhancement)
                        if let Some(advisory_type) = e
                            .attributes()
                            .filter_map(|a| a.ok())
                            .find(|a| a.key.as_ref() == b"type")
                        {
                            let type_str = std::str::from_utf8(&advisory_type.value).unwrap_or("");
                            current_type = Some(UpdateType::from_str(type_str));
                        }
                        current_packages.clear();
                    } else if name_str == "filename" || name_str == "name" {
                        current_advisory = Some(String::new());
                    }
                }
                Ok(Event::Text(e)) => {
                    if let Some(ref mut advisory) = current_advisory {
                        advisory.push_str(&e.unescape().unwrap_or_default());
                    }
                }
                Ok(Event::End(e)) => {
                    let name = e.name();
                    let name_str = std::str::from_utf8(name.as_ref()).unwrap_or("");

                    if name_str == "filename" || name_str == "name" {
                        if let Some(ref pkg_name) = current_advisory {
                            if !pkg_name.is_empty() {
                                current_packages.push(pkg_name.clone());
                            }
                        }
                        current_advisory = None;
                    } else if name_str == "update" {
                        // 为所有相关包设置更新类型
                        if let Some(update_type) = current_type {
                            for pkg_name in &current_packages {
                                // 只设置更"高级"的类型
                                let existing = update_types.get(pkg_name);
                                let should_update = match existing {
                                    Some(existing_type) => {
                                        // security > bugfix > enhancement > standard
                                        let rank = |t: &UpdateType| -> u8 {
                                            match t {
                                                UpdateType::Security => 4,
                                                UpdateType::Bugfix => 3,
                                                UpdateType::Enhancement => 2,
                                                UpdateType::Recommended => 1,
                                                UpdateType::Standard => 0,
                                            }
                                        };
                                        rank(&update_type) > rank(existing_type)
                                    }
                                    None => true,
                                };
                                if should_update {
                                    update_types.insert(pkg_name.clone(), update_type);
                                }
                            }
                        }
                        current_type = None;
                        current_packages.clear();
                    }
                }
                Ok(Event::Eof) => break,
                Err(e) => return Err(CuDnfError::RepoError(format!("XML parse error: {}", e))),
                _ => {}
            }
            buf.clear();
        }

        Ok(update_types)
    }
}

/// PackageInfo 构建器
#[derive(Default)]
struct PackageInfoBuilder {
    name: String,
    epoch: u32,
    version: String,
    release: String,
    arch: String,
    summary: String,
    description: String,
    url: String,
    license: String,
    vendor: String,
    group: String,
    size: PackageSize,
    sourcerpm: Option<String>,
    buildhost: Option<String>,
    location: String,
    checksum: String,
    requires: Vec<Dependency>,
    provides: Vec<Dependency>,
    conflicts: Vec<Dependency>,
    obsoletes: Vec<Dependency>,
}

impl PackageInfoBuilder {
    fn build(self) -> Option<PackageInfo> {
        if self.name.is_empty() {
            return None;
        }

        Some(PackageInfo {
            nevra: Nevra {
                name: self.name.clone(),
                epoch: self.epoch,
                version: self.version,
                release: self.release,
                arch: self.arch,
            },
            name: self.name,
            summary: self.summary,
            description: self.description,
            url: self.url,
            license: self.license,
            vendor: self.vendor,
            group: self.group,
            size: self.size,
            files: Vec::new(),
            provides: self.provides,
            requires: self.requires,
            conflicts: self.conflicts,
            obsoletes: self.obsoletes,
            sourcerpm: self.sourcerpm,
            buildhost: self.buildhost,
            location: self.location,
            checksum: self.checksum,
            update_type: UpdateType::default(),
            repo_id: String::new(),
        })
    }
}

/// 包信息结构
#[derive(Debug, Clone)]
pub struct PackageInfo {
    /// NEVRA
    pub nevra: Nevra,
    /// 包名 (不含版本)
    pub name: String,
    /// 摘要
    pub summary: String,
    /// 描述
    pub description: String,
    /// URL
    pub url: String,
    /// 许可证
    pub license: String,
    /// 供应商
    pub vendor: String,
    /// 组
    pub group: String,
    /// 包大小
    pub size: PackageSize,
    /// 文件列表
    pub files: Vec<String>,
    /// 依赖提供
    pub provides: Vec<Dependency>,
    /// 依赖需求
    pub requires: Vec<Dependency>,
    /// 冲突
    pub conflicts: Vec<Dependency>,
    /// 废弃
    pub obsoletes: Vec<Dependency>,
    /// 源 RPM
    pub sourcerpm: Option<String>,
    /// 构建主机
    pub buildhost: Option<String>,
    /// 包路径
    pub location: String,
    /// 校验和
    pub checksum: String,
    /// 更新类型 (security/bugfix/enhancement)
    pub update_type: UpdateType,
    /// 来源仓库 ID
    pub repo_id: String,
}

/// filelists.xml 里命中某个文件路径的包
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilelistMatch {
    /// 包名
    pub name: String,
    /// epoch
    pub epoch: u32,
    /// 版本
    pub version: String,
    /// release
    pub release: String,
    /// 架构
    pub arch: String,
}

impl FilelistMatch {
    /// 用于与 `PackageInfo` 比对的 NEVRA 键
    pub fn nevra_key(&self) -> (String, u32, String, String, String) {
        (
            self.name.clone(),
            self.epoch,
            self.version.clone(),
            self.release.clone(),
            self.arch.clone(),
        )
    }
}

impl Default for PackageInfo {
    fn default() -> Self {
        Self {
            nevra: Nevra::default(),
            name: String::new(),
            summary: String::new(),
            description: String::new(),
            url: String::new(),
            license: String::new(),
            vendor: String::new(),
            group: String::new(),
            size: PackageSize::default(),
            files: Vec::new(),
            provides: Vec::new(),
            requires: Vec::new(),
            conflicts: Vec::new(),
            obsoletes: Vec::new(),
            sourcerpm: None,
            buildhost: None,
            location: String::new(),
            checksum: String::new(),
            update_type: UpdateType::default(),
            repo_id: String::new(),
        }
    }
}

/// 包大小
#[derive(Debug, Clone, Default)]
pub struct PackageSize {
    /// 归档大小
    pub archive: u64,
    /// 安装后大小
    pub installed: u64,
    /// 包大小
    pub package: u64,
}

/// 更新类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UpdateType {
    /// 普通更新
    #[default]
    Standard,
    /// 安全更新
    Security,
    /// Bug 修复更新
    Bugfix,
    /// 增强功能更新
    Enhancement,
    /// 推荐更新
    Recommended,
}

impl UpdateType {
    /// 从字符串解析更新类型
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "security" => UpdateType::Security,
            "bugfix" => UpdateType::Bugfix,
            "enhancement" => UpdateType::Enhancement,
            "recommended" => UpdateType::Recommended,
            _ => UpdateType::Standard,
        }
    }

    /// 检查是否为安全相关更新
    pub fn is_security(&self) -> bool {
        matches!(self, UpdateType::Security)
    }

    /// 检查是否为 bugfix 更新
    pub fn is_bugfix(&self) -> bool {
        matches!(self, UpdateType::Bugfix)
    }

    /// 检查是否为增强功能更新
    pub fn is_enhancement(&self) -> bool {
        matches!(self, UpdateType::Enhancement)
    }
}

/// 依赖关系
#[derive(Debug, Clone)]
pub struct Dependency {
    pub name: String,
    pub flags: DepFlags,
    pub epoch: u32,
    pub version: String,
    pub release: String,
}

/// 依赖标志
#[derive(Debug, Clone, Default)]
pub struct DepFlags(u8);

impl DepFlags {
    pub const LESS: Self = Self(1);
    pub const GREATER: Self = Self(2);
    pub const EQUAL: Self = Self(4);

    pub fn contains(&self, other: DepFlags) -> bool {
        self.0 & other.0 != 0
    }

    /// 获取原始位值
    pub fn raw(&self) -> u8 {
        self.0
    }

    /// 从 RPM flags 字符串解析（primary.xml 中的 rpm:entry flags 属性）
    /// 格式: "LT", "GT", "EQ", "LE" (LESS|EQUAL), "GE" (GREATER|EQUAL)
    pub fn from_rpm_flags(s: &str) -> Self {
        let mut flags = DepFlags::default();
        for c in s.bytes() {
            match c {
                b'L' => flags.0 |= DepFlags::LESS.0,
                b'G' => flags.0 |= DepFlags::GREATER.0,
                b'E' => flags.0 |= DepFlags::EQUAL.0,
                _ => {}
            }
        }
        flags
    }
}

/// 包 NEVRA 标识
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Nevra {
    pub name: String,
    pub epoch: u32,
    pub version: String,
    pub release: String,
    pub arch: String,
}

impl Nevra {
    /// 从 RPM 文件名解析
    pub fn from_filename(filename: &str) -> Option<Self> {
        // vim-9.0-1.oe2403.x86_64.rpm
        let filename = filename.trim_end_matches(".rpm");

        // 找到最后一个 . 之前的位置来分离 arch
        let last_dot_pos = filename.rfind('.')?;
        let arch = filename[last_dot_pos + 1..].to_string();

        // 找到架构前面最近的 - 来分离 version-release
        let before_arch = &filename[..last_dot_pos];
        let last_dash_pos = before_arch.rfind('-')?;

        let release = before_arch[last_dash_pos + 1..].to_string();
        let version_release = &before_arch[..last_dash_pos];
        let last_dash_pos2 = version_release.rfind('-')?;

        let version = version_release[last_dash_pos2 + 1..].to_string();
        let name = version_release[..last_dash_pos2].to_string();

        Some(Nevra {
            name,
            epoch: 0,
            version,
            release,
            arch,
        })
    }
}

impl fmt::Display for Nevra {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.epoch > 0 {
            write!(
                f,
                "{}-{}:{}-{}.{}",
                self.name, self.epoch, self.version, self.release, self.arch
            )
        } else {
            write!(
                f,
                "{}-{}-{}.{}",
                self.name, self.version, self.release, self.arch
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_nevra_from_filename() {
        let nevra = Nevra::from_filename("vim-9.0-1.oe2403.x86_64.rpm").unwrap();
        assert_eq!(nevra.name, "vim");
        assert_eq!(nevra.version, "9.0");
        assert_eq!(nevra.release, "1.oe2403");
        assert_eq!(nevra.arch, "x86_64");
    }

    #[test]
    fn test_nevra_to_string() {
        let nevra = Nevra {
            name: "vim".to_string(),
            epoch: 0,
            version: "9.0".to_string(),
            release: "1.oe2403".to_string(),
            arch: "x86_64".to_string(),
        };
        assert_eq!(nevra.to_string(), "vim-9.0-1.oe2403.x86_64");

        let nevra2 = Nevra {
            name: "vim".to_string(),
            epoch: 1,
            version: "9.0".to_string(),
            release: "1.oe2403".to_string(),
            arch: "x86_64".to_string(),
        };
        assert_eq!(nevra2.to_string(), "vim-1:9.0-1.oe2403.x86_64");
    }

    #[test]
    fn test_dep_flags() {
        assert!(DepFlags::LESS.contains(DepFlags::LESS));
        assert!(!DepFlags::LESS.contains(DepFlags::GREATER));
    }

    #[test]
    fn test_parse_repomd() {
        let xml_content = r#"<?xml version="1.0" encoding="UTF-8"?>
<repomd xmlns="http://linux.duke.edu/metadata/repo">
  <revision>1700000000</revision>
  <data type="primary">
    <location href="repodata/primary.xml.gz"/>
    <checksum type="sha256">a1b2c3d4e5f6</checksum>
    <timestamp>1700000000</timestamp>
  </data>
  <data type="filelists">
    <location href="repodata/filelists.xml.gz"/>
    <checksum type="sha256">b2c3d4e5f6a1</checksum>
    <timestamp>1700000000</timestamp>
  </data>
  <data type="other">
    <location href="repodata/other.xml.gz"/>
  </data>
</repomd>"#;

        let locations = MetadataParser::parse_repomd(xml_content.as_bytes()).unwrap();

        assert_eq!(locations.len(), 3);

        let primary = MetadataParser::get_location(&locations, MetadataType::Primary).unwrap();
        assert_eq!(primary.path, "repodata/primary.xml.gz");

        let filelists = MetadataParser::get_location(&locations, MetadataType::Filelists).unwrap();
        assert_eq!(filelists.path, "repodata/filelists.xml.gz");

        let other = MetadataParser::get_location(&locations, MetadataType::Other).unwrap();
        assert_eq!(other.path, "repodata/other.xml.gz");
    }

    #[test]
    fn test_parse_repomd_with_empty_type() {
        let xml_content = r#"<?xml version="1.0" encoding="UTF-8"?>
<repomd>
  <data type="unknown">
    <location href="repodata/unknown.xml.gz"/>
  </data>
</repomd>"#;

        let locations = MetadataParser::parse_repomd(xml_content.as_bytes()).unwrap();
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].kind, MetadataType::Unknown);
    }

    #[test]
    fn test_parse_primary() {
        let xml_content = r#"<?xml version="1.0" encoding="UTF-8"?>
<metadata xmlns="http://linux.duke.edu/metadata/common">
  <package type="rpm">
    <name>vim</name>
    <arch>x86_64</arch>
    <version epoch="0" ver="9.0" rel="1.oe2403"/>
    <checksum type="sha256" pkgid="YES">a1b2c3d4e5f6</checksum>
    <summary>Vi IMproved</summary>
    <description>Vim is an improved version of the vi editor</description>
    <url>https://www.vim.org/</url>
    <license>GPLv3+</license>
    <vendor>OpenEuler</vendor>
    <group>Applications/Text</group>
    <buildhost>build.example.com</buildhost>
    <sourcerpm>vim-9.0-1.oe2403.src.rpm</sourcerpm>
    <size package="1823645"/>
    <time file="1700000000" build="1700000000"/>
    <location href="Packages/v/vim-9.0-1.oe2403.x86_64.rpm"/>
  </package>
  <package type="rpm">
    <name>bash</name>
    <arch>x86_64</arch>
    <version epoch="0" ver="5.2" rel="15.0.1.x86_64"/>
    <checksum type="sha256" pkgid="YES">b2c3d4e5f6a1</checksum>
    <summary>GNU Bourne Again Shell</summary>
    <description>The GNU Bourne Again shell</description>
    <url>https://www.gnu.org/software/bash/</url>
    <license>GPLv3+</license>
    <vendor>OpenEuler</vendor>
    <group>System/Shells</group>
    <size package="1234567"/>
    <location href="Packages/b/bash-5.2-15.0.1.x86_64.rpm"/>
  </package>
</metadata>"#;

        let packages = MetadataParser::parse_primary(xml_content.as_bytes()).unwrap();

        assert_eq!(packages.len(), 2);

        let vim = &packages[0];
        assert_eq!(vim.name, "vim");
        assert_eq!(vim.nevra.name, "vim");
        assert_eq!(vim.nevra.version, "9.0");
        assert_eq!(vim.nevra.release, "1.oe2403");
        assert_eq!(vim.nevra.arch, "x86_64");
        assert_eq!(vim.summary, "Vi IMproved");
        assert_eq!(vim.url, "https://www.vim.org/");
        assert_eq!(vim.license, "GPLv3+");
        assert_eq!(vim.size.package, 1823645);
        assert_eq!(vim.location, "Packages/v/vim-9.0-1.oe2403.x86_64.rpm");
        assert_eq!(vim.checksum, "a1b2c3d4e5f6");

        let bash = &packages[1];
        assert_eq!(bash.name, "bash");
        assert_eq!(bash.nevra.version, "5.2");
    }

    #[test]
    fn test_parse_primary_with_epoch() {
        let xml_content = r#"<?xml version="1.0" encoding="UTF-8"?>
<metadata xmlns="http://linux.duke.edu/metadata/common">
  <package type="rpm">
    <name>glibc</name>
    <arch>x86_64</arch>
    <version epoch="2" ver="2.34" rel="4.oe2403"/>
    <checksum type="sha256" pkgid="YES">c3d4e5f6a1b2</checksum>
    <summary>GNU C Library</summary>
    <description>The GNU C Library</description>
    <url>https://www.gnu.org/software/glibc/</url>
    <license>LGPLv2.1+</license>
    <vendor>OpenEuler</vendor>
    <group>System/Libraries</group>
    <size package="5000000"/>
    <location href="Packages/g/glibc-2.34-4.oe2403.x86_64.rpm"/>
  </package>
</metadata>"#;

        let packages = MetadataParser::parse_primary(xml_content.as_bytes()).unwrap();

        assert_eq!(packages.len(), 1);
        let glibc = &packages[0];
        assert_eq!(glibc.nevra.epoch, 2);
        assert_eq!(glibc.nevra.name, "glibc");
        assert_eq!(glibc.nevra.version, "2.34");
        assert_eq!(glibc.nevra.release, "4.oe2403");
    }
}
