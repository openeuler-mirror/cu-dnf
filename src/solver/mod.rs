//! 依赖求解模块
//!
//! 提供依赖求解功能，包括：
//! - 依赖关系建模
//! - 依赖求解算法
//! - 冲突检测与解决
//! - 事务构建
//! - 事务执行与回滚

mod depsolve;
mod rules;
#[allow(clippy::module_inception)]
mod solver;
mod transaction;

pub use depsolve::{DependencySolver, SolveJob, SolverConfig, SolverResult};
pub use rules::{ConflictDetector, Problem, ProblemSeverity, Rule, RuleType};
pub use solver::{Solvable, SolvableSet, SolverPolicy};
pub use transaction::{
    ExecutionState, RollbackInfo, RollbackItem, RollbackOperation, Transaction, TransactionAction,
    TransactionCallback, TransactionExecutor, TransactionExecutorConfig, TransactionItem,
    TransactionProgress,
};
