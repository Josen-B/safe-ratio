# safe-ratio

[English](https://github.com/Josen-B/safe-ratio/blob/main/README.md)

`safe-ratio` 是一个 Rust 命令行工具，按有效代码行数统计每个 Cargo 包、每组组件和整体的 Safe Code 占比。可以直接指定目录和包名，也可以从清单读取统计范围。工具直接读取源码，无需编译被统计的项目。

## 快速开始

构建工具需要 Rust 1.85 或更新版本及 Cargo。运行时需要能在命令行调用 Git。

发布到 crates.io 后，可用以下命令安装。

```bash
cargo install safe-ratio --locked
```

也可以直接从 GitHub 安装最新代码。

```bash
cargo install --git https://github.com/Josen-B/safe-ratio.git --locked
```

在要统计的 Git 仓库根目录执行以下命令，扫描当前目录及其子目录中的所有 Cargo 包。

```bash
safe-ratio .
```

默认输出表格。每个包占一行，每组之后显示小计，最后一行 `overall` 显示整体占比。运行 `safe-ratio --help` 可查看全部参数。

## 选择组件

以 [TGOSKits](https://github.com/rcore-os/tgoskits) 为例，在仓库根目录按目录统计七组组件。

```bash
safe-ratio os/arceos components drivers fs memory net platforms
```

也可以使用各包 `Cargo.toml` 中的 `[package].name` 精确选择组件。

```bash
safe-ratio ax-hal ax-runtime ax-net
```

目录会递归选中其下的包。目录与包同名时优先匹配目录。多个选择范围重叠时，每个包只计入最先匹配的组。包名有歧义时，请改用相对目录路径。

### 使用清单并导出 CSV

把常用的统计范围保存为 `components.txt`。每行可以写一个目录或一个包名，空行和以 `#` 开头的注释行会被忽略。目录路径相对于运行命令时的工作目录解析。

```text
# ArceOS 和共享组件
os/arceos
components
drivers
fs
memory
net
platforms
```

```bash
safe-ratio --list components.txt
safe-ratio --list components.txt --csv > safe-lines.csv
```

CSV 中的 `scope` 区分组件明细（`component`）、分组小计（`group`）和整体汇总（`overall`）。如果要自行汇总，请只对 `component` 行求和，避免重复计算。

| 字段 | 含义 |
| --- | --- |
| `group` | 命令行或清单中的目录或包名 |
| `package`、`relative_path` | Cargo 包名和相对路径 |
| `file_count` | 统计的 Rust 文件数 |
| `safe_lines`、`unsafe_lines` | Safe 和 Unsafe 有效代码行数 |
| `total_lines` | 两类有效代码行数之和 |
| `safe_percent` | Safe 行数占有效代码行数的百分比 |

## 如何计算

**Safe Code 占比 = Safe 有效行数 ÷ 全部有效行数 × 100%**。分组和整体先分别累加行数，再计算百分比。有效行数为零时显示 `N/A`。

工具通过 `git ls-files` 获取 Git 跟踪的文件，读取工作区当前内容。每个 `.rs` 文件归属于最近一级包含 `[package]` 的 Cargo 包。选中包内的测试、示例和 `build.rs` 也会计入。README、清单文件和未跟踪文件均排除在外。

工具使用 `rustc_lexer` 进行词法分析，按以下规则统计物理行。

- 跳过空行和纯注释行，包括文档注释和嵌套块注释。代码与注释共存的行仍计一行，单独的花括号也计一行。
- 显式 `unsafe { ... }` 块和 `unsafe fn` 从 `unsafe` 关键字所在行到结束花括号所在行，所有有效行都计入 Unsafe。
- 对于 `unsafe impl`、`unsafe trait`、`unsafe extern` 等其他声明，只标记 `unsafe` 关键字所在行。
- 同一行出现多个 Unsafe 区域只计一次。Safe 和 Unsafe 混合的行归入 Unsafe。注释和字符串中的 `unsafe` 不影响分类。

例如，下面的函数有 5 行有效代码，其中 Unsafe 块占 3 行，Safe Code 占比为 40%。

```rust
fn first(bytes: &[u8; 4]) -> u8 {
    // 数组长度为 4，索引 0 有效。
    unsafe {
        *bytes.get_unchecked(0)
    }
}
```

统计基于宏展开前的源码，包含条件编译分支。该比例反映源码中 Unsafe 区域的规模，不能证明程序的内存安全性。

## 许可证

Copyright 2026 Josen-B

本项目采用 [Apache License 2.0](https://github.com/Josen-B/safe-ratio/blob/main/LICENSE)。
