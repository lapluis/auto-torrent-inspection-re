# TOML 规则配置

ATI 将规则拆成两层：Rust 检查器负责解析 torrent、Matroska、FLAC、CUE、字体和字幕等结构；TOML 负责声明哪些结果生效、严重级别以及可数据化的参数。这样既不会在配置文件中重新实现媒体解析器，也能在不重新编译的情况下调整发布规范。

## 加载顺序

- `ati-cli --config custom.toml <输入>`：显式加载配置；未指定时使用编译进程序的默认配置。
- `ati-cli check-config custom.toml`：只解析和验证配置。
- `ati-cli print-config`：输出当前二进制内置的完整默认配置。
- 桌面版和库的默认入口：优先读取 `ATI_RULES_CONFIG` 环境变量，其次读取可执行文件同目录的 `ati-rules.toml`，最后使用编译进程序的默认配置。
- `inspect_path_with_rules`：库调用者可以自行构造并复用 `RuleSet`。

外部 TOML 会递归覆盖内置 [`ati-rules.toml`](../ati-rules.toml)，因此可以只写差异项。`schema_version` 用于拒绝不兼容的未来格式。

> Windows PowerShell 5.1 的 `>` 重定向会输出 UTF-16；导出配置请使用 `ati-cli print-config | Set-Content -Encoding utf8 my-rules.toml`，或在 `cmd.exe` 中重定向。

## 配置区域

| 区域 | 用途 |
|---|---|
| `limits` | 路径、图片、封面和 FLAC 压缩率阈值 |
| `torrent` | 允许的协议、区块大小、种子文件名表达式和 Tracker 顺序 |
| `naming` | VCB-S 命名组成表达式、区域扩展名与标准子目录 |
| `media` | 音轨/字幕语言以及默认章节名和语言 |
| `album` | 专辑禁止携带的文件扩展名 |
| `rules.<code>` | 单条检查结果的开关与严重级别 |

严重级别只能是 `info`、`warning` 或 `error`。规则代码是报告和 JSON 中稳定的 `code`，例如：

```toml
[rules.flac-compression]
enabled = true
severity = "info"

[rules.mka-without-mkv]
enabled = false
severity = "error"
```

## 新增规则

新增检查器时应使用稳定且唯一的 kebab-case 规则代码，将其加入 `KNOWN_RULES` 和默认 TOML，并为默认策略、关闭规则及严重级别覆盖添加测试。只有阈值、允许列表和表达式应进入 TOML；需要读取二进制结构或关联多个文件的判断继续保留在 Rust 检查器中。

## 规则代码与默认值

所有规则代码、默认开关和严重级别都定义在 [`ati-rules.toml`](../ati-rules.toml) 的 `[rules]` 区域；`ati-cli print-config` 可导出当前二进制的完整版本。新增检查器时必须同时更新 `KNOWN_RULES`、默认 TOML 和测试，避免外部配置引用不存在的规则。

阈值参数位于 `limits`，例如 `png_compression_warn_ratio` 默认 `0.90`，合法范围为 0–1。规则的实际覆盖范围见 [rule-coverage.md](rule-coverage.md)。
