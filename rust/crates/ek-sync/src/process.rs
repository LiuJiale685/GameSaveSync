// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 游戏进程检测抽象（对应 .NET IGameProcessChecker）。
//! 真实实现在 ek-ui（Windows 进程枚举）；测试与无监控场景用 NoopProcessChecker。

/// 游戏进程检测接口。
pub trait GameProcessChecker: Send + Sync {
    /// 给定进程名列表（或可执行文件路径）中是否有任一正在运行。
    fn is_any_running(&self, process_names: &[String], executable_path: Option<&str>) -> bool;
}

/// 永远返回 false 的空实现（无监控 / 测试用）。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopProcessChecker;

impl GameProcessChecker for NoopProcessChecker {
    fn is_any_running(&self, _process_names: &[String], _executable_path: Option<&str>) -> bool {
        false
    }
}

/// 固定返回指定结果的测试实现。
#[derive(Debug, Default, Clone)]
pub struct FixedProcessChecker {
    /// 是否报告“正在运行”。
    pub running: bool,
}

impl GameProcessChecker for FixedProcessChecker {
    fn is_any_running(&self, _process_names: &[String], _executable_path: Option<&str>) -> bool {
        self.running
    }
}
