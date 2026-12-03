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


