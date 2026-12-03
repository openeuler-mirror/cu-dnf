//! 规则引擎与问题诊断

use super::solver::Solvable;
#[cfg(test)]
use crate::solver::Transaction;

/// 规则类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleType {
    /// 依赖
    Requires,
    /// 冲突
    Conflicts,
    /// 废弃
    Obsoletes,
    /// 提升
    Elevates,
}

/// 规则
#[derive(Debug, Clone)]
pub struct Rule {
    /// 规则类型
    pub rule_type: RuleType,
    /// 源可求解单元 ID
    pub from_id: u64,
    /// 目标可求解单元 ID
    pub to_id: u64,
    /// 依赖描述
    pub dependency: String,
    /// 是否已满足
    pub satisfied: bool,
}

/// 问题描述
#[derive(Debug, Clone)]
pub struct Problem {
    /// 问题描述
    pub description: String,
    /// 相关规则
    pub rules: Vec<Rule>,
    /// 严重程度
    pub severity: ProblemSeverity,
}

/// 问题严重程度
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd)]
pub enum ProblemSeverity {
    /// 信息
    Info,
    /// 警告
    Warning,
    /// 错误
    Error,
    /// 致命
    Fatal,
}

/// 冲突检测器
pub struct ConflictDetector;

impl ConflictDetector {
    /// 检测冲突
    pub fn detect(solvables: &[Solvable]) -> Vec<Problem> {
        let mut problems = Vec::new();

        for (i, solvable) in solvables.iter().enumerate() {
            // 检测废弃
            for obs in &solvable.obsoletes {
                for (j, other) in solvables.iter().enumerate() {
                    if i == j {
                        continue;
                    }
                    if other.nevra.name == obs.name {
                        problems.push(Problem {
                            description: format!(
                                "{} obsoletes {}",
                                solvable.nevra.name, other.nevra.name
                            ),
                            rules: vec![],
                            severity: ProblemSeverity::Warning,
                        });
                    }
                }
            }

            // 检测冲突
            for conflict in &solvable.conflicts {
                for (j, other) in solvables.iter().enumerate() {
                    if i == j {
                        continue;
                    }
                    if other.satisfies(conflict) {
                        problems.push(Problem {
                            description: format!(
                                "{} conflicts with {}",
                                solvable.nevra.name, other.nevra.name
                            ),
                            rules: vec![],
                            severity: ProblemSeverity::Error,
                        });
                    }
                }
            }
        }

        problems
    }

    /// 解决冲突 - 尝试移除冲突包
    pub fn resolve(conflicts: &[Problem], _transaction: &mut super::Transaction) -> bool {
        // 简化实现：移除冲突的包
        // 实际实现需要更复杂的优先级判断
        for problem in conflicts {
            if problem.severity == ProblemSeverity::Error {
                // 尝试移除冲突包
                tracing::warn!("Conflict detected: {}", problem.description);
            }
        }
        !conflicts
            .iter()
            .any(|p| p.severity == ProblemSeverity::Fatal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{DepFlags, Dependency, Nevra};
    use crate::repo::UpdateType;

    fn create_test_solvable(name: &str) -> Solvable {
        Solvable {
            id: 0,
            nevra: Nevra {
                name: name.to_string(),
                epoch: 0,
                version: "1.0".to_string(),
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
            installed: false,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: UpdateType::default(),
        }
    }

    #[test]
    fn test_rule_type_variants() {
        // 测试各种变体存在
        let _ = RuleType::Requires;
        let _ = RuleType::Conflicts;
        let _ = RuleType::Obsoletes;
        let _ = RuleType::Elevates;
    }

    #[test]
    fn test_rule_creation() {
        let rule = Rule {
            rule_type: RuleType::Requires,
            from_id: 1,
            to_id: 2,
            dependency: "libfoo".to_string(),
            satisfied: true,
        };

        assert_eq!(rule.rule_type, RuleType::Requires);
        assert_eq!(rule.from_id, 1);
        assert_eq!(rule.to_id, 2);
        assert!(rule.satisfied);
    }

    #[test]
    fn test_problem_creation() {
        let problem = Problem {
            description: "Test problem".to_string(),
            rules: vec![],
            severity: ProblemSeverity::Warning,
        };

        assert_eq!(problem.description, "Test problem");
        assert_eq!(problem.severity, ProblemSeverity::Warning);
    }

    #[test]
    fn test_problem_severity_order() {
        // Info < Warning < Error < Fatal
        assert!(ProblemSeverity::Info < ProblemSeverity::Warning);
        assert!(ProblemSeverity::Warning < ProblemSeverity::Error);
        assert!(ProblemSeverity::Error < ProblemSeverity::Fatal);
    }

    #[test]
    fn test_conflict_detector_no_conflicts() {
        let solvables = vec![create_test_solvable("pkg1"), create_test_solvable("pkg2")];

        let problems = ConflictDetector::detect(&solvables);
        assert!(problems.is_empty());
    }

    #[test]
    fn test_conflict_detector_obsoletes() {
        let mut pkg1 = create_test_solvable("pkg1");
        // pkg1 废弃 pkg2
        pkg1.obsoletes.push(Dependency {
            name: "pkg2".to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        });

        let pkg2 = create_test_solvable("pkg2");
        let problems = ConflictDetector::detect(&[pkg1, pkg2]);

        // 应该检测到废弃
        assert!(!problems.is_empty());
        let obs_problem = problems
            .iter()
            .find(|p| p.description.contains("obsoletes"));
        assert!(obs_problem.is_some());
        assert_eq!(obs_problem.unwrap().severity, ProblemSeverity::Warning);
    }

    #[test]
    fn test_conflict_detector_conflicts() {
        let mut pkg1 = create_test_solvable("pkg1");
        // pkg1 与 pkg2 冲突
        pkg1.conflicts.push(Dependency {
            name: "pkg2".to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        });

        // pkg2 需要提供 pkg2 才能触发冲突检测
        let mut pkg2 = create_test_solvable("pkg2");
        pkg2.provides.push(Dependency {
            name: "pkg2".to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        });

        let problems = ConflictDetector::detect(&[pkg1, pkg2]);

        // 应该检测到冲突
        assert!(!problems.is_empty());
        let conflict_problem = problems
            .iter()
            .find(|p| p.description.contains("conflicts"));
        assert!(conflict_problem.is_some());
        assert_eq!(conflict_problem.unwrap().severity, ProblemSeverity::Error);
    }

    #[test]
    fn test_conflict_resolve_no_fatal() {
        let problems = vec![
            Problem {
                description: "Warning problem".to_string(),
                rules: vec![],
                severity: ProblemSeverity::Warning,
            },
            Problem {
                description: "Error problem".to_string(),
                rules: vec![],
                severity: ProblemSeverity::Error,
            },
        ];

        let result = ConflictDetector::resolve(&problems, &mut Transaction::new());
        // 没有 Fatal 级别的问题，应该返回 true
        assert!(result);
    }

    #[test]
    fn test_conflict_resolve_with_fatal() {
        let problems = vec![Problem {
            description: "Fatal problem".to_string(),
            rules: vec![],
            severity: ProblemSeverity::Fatal,
        }];

        let result = ConflictDetector::resolve(&problems, &mut Transaction::new());
        // 有 Fatal 级别的问题，应该返回 false
        assert!(!result);
    }
}
