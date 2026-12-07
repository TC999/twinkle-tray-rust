//! 控制台窗口策略（release 构建不显示后台黑窗口）。
//!
//! 背景：release 构建是 **windows 子系统**（`src/main.rs` 顶部的
//! `windows_subsystem = "windows"`），双击启动时不会挂一个后台黑窗口。代价是进程
//! 默认没有控制台，`println!` 的字节会被 WriteFile 静默丢弃——真机实测（Rust 1.100 /
//! Win11）：无效 stdout 句柄下 `println!`/`eprintln!` 既不 panic 也不阻塞，只是什么都不显示。
//!
//! 等价语义（origin/src/electron.js）：
//! - L42-L52 `reopenAppWithConsole()`：`--show-console` 开关 → 新开控制台窗口；
//! - L1025-L1027：`!isDev && settings.showConsole && !app.commandLine.hasSwitch("console")`
//!   → 同样新开（设置页文案「Show console window (requires restart)」对应的就是它）；
//! - L37 `mirrorLog: (isDev || hasSwitch("console"))`：控制台输出是否镜像到 stdout。
//!
//! 原版靠「以 conhost.exe 重新拉起自身」实现，这里用同进程的 AttachConsole/AllocConsole
//! 等价替换（AGENTS.md §3.1：可观察行为相同——控制台窗口出现、日志可见），
//! 省掉一次进程重启，也避免「设置开关 → 重启 → 开关仍是 true → 再重启」的循环。
//!
//! 句柄语义（真机实测，勿"优化"）：
//! 1. `std::io::stdout()` 每次写入都重新 `GetStdHandle`，因此 Attach/AllocConsole 之后
//!    无需 `SetStdHandle` 或重建 `Stdout`，后续 `println!` 自然落到新控制台；
//! 2. `AttachConsole` **只覆盖原本无效的句柄**，已经重定向的管道不受影响。
//!    正因如此，monitor worker 子进程**不需要**自己 attach：它的 stdout 是 IPC 行协议
//!    管道、stderr 继承主进程，日志可见性完全由主进程的控制台状态决定。

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Console::{
    AllocConsole, AttachConsole, GetConsoleWindow, SetConsoleOutputCP, ATTACH_PARENT_PROCESS,
};

/// 进程当前是否已有可用控制台（`attach_parent` / `ensure_console` 的结果缓存）。
/// 只在启动阶段的主线程调用，Ordering::Relaxed 足够（无并发写入）。
static CONSOLE_READY: AtomicBool = AtomicBool::new(false);

/// 控制台里显示中文所需的代码页（等价 `chcp 65001`）。
const CP_UTF8: u32 = 65001;

/// 附加到父进程已有的控制台；父进程没有控制台时**什么都不做**（绝不开新窗口）。
///
/// 主进程的默认路径：从终端/`cargo run` 启动时输出可见，从资源管理器双击启动时
/// 静默降级——这正是「release 不出现黑窗口」的要求。
///
/// 返回进程最终是否拥有控制台。
pub fn attach_parent() -> bool {
    prepare(false)
}

/// 确保进程拥有控制台：先尝试附加父进程控制台，失败则新开一个窗口。
///
/// 仅当用户显式要求时才调用（`--console` / `--show-console` / `settings.showConsole`），
/// 等价原版 `reopenAppWithConsole`。
///
/// 返回进程最终是否拥有控制台。
pub fn ensure_console() -> bool {
    prepare(true)
}

/// 进程当前是否已有控制台。
pub fn has_console() -> bool {
    !unsafe { GetConsoleWindow() }.is_invalid()
}

/// `allow_alloc = false` 时只附加、不新建；`true` 时附加失败再 AllocConsole。
fn prepare(allow_alloc: bool) -> bool {
    if CONSOLE_READY.load(Ordering::Relaxed) {
        return true;
    }
    // SAFETY: 只调用 Win32 控制台 API，参数为固定常量，无指针/生命周期不变量。
    let ok = unsafe { prepare_inner(allow_alloc) };
    if ok {
        CONSOLE_READY.store(true, Ordering::Relaxed);
    }
    ok
}

/// SAFETY: 调用方在启动阶段调用；Win32 控制台 API 本身线程安全。
unsafe fn prepare_inner(allow_alloc: bool) -> bool {
    // 已经有控制台（debug 构建的控制台子系统、或父进程已分配）：什么都不做。
    if !GetConsoleWindow().is_invalid() {
        return true;
    }
    // 父进程有控制台就附加过去（GUI 子系统进程从 cmd/pwsh/cargo 启动时的常规路径）。
    let mut ok = AttachConsole(ATTACH_PARENT_PROCESS).is_ok();
    let mut allocated = false;
    if !ok && allow_alloc {
        ok = AllocConsole().is_ok();
        allocated = ok;
    }
    // 只改**自己新建**的控制台代码页：附加到别人的控制台时动代码页会留下副作用
    // （用户 shell 的 chcp 被永久改掉），因此那种情况保持原样。
    if allocated {
        let _ = SetConsoleOutputCP(CP_UTF8);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试进程（控制台子系统）本来就有控制台：attach_parent 必须返回 true 且幂等。
    #[test]
    fn attach_parent_is_idempotent() {
        assert!(has_console(), "cargo test 的进程应当已有控制台");
        assert!(attach_parent());
        assert!(attach_parent());
        assert!(ensure_console());
    }
}
