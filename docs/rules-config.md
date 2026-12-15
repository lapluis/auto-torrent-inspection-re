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
| `media` | 是否启用本地 ffprobe、常用轨道语言、默认章节名和语言 |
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

## 媒体和路径

`media.use_ffprobe` 默认开启。深度检查只从 PATH 的绝对目录寻找 ffprobe。找不到工具时，原生 Matroska 检查仍会运行，`media-unverified` 按项目汇总缺少的检查。显式关闭时不再提示跳过 MKV 的附加检查，MP4 仍会提示未能读取轨道。

`media.spoken_languages` 是常用语种表。未标注语言和超出常用语种表分别处理。后者默认只要求复核。默认章节正则必须包含名为 `number` 的捕获组。

`limits.max_path_chars` 默认 256。按 Windows UTF-16 代码单元计算，从模拟盘根 `D:\` 开始，包括项目根名和分隔符。单文件种子只计算一次文件名。

## 规则代码与默认值

默认 [规则表](../ati-rules.toml) 的 `[rules]` 同时作为外部配置的允许列表。用 `ati-cli print-config` 查看内置配置。新增诊断时，在 Rust 中使用稳定的短横线分隔代码，在 TOML 登记开关和严重级别，并添加相应测试。测试会检查代码与配置的双向覆盖和默认级别。外部覆盖只影响最终诊断，不会跳过文件解析或影响其他独立检查。

阈值参数位于 `limits`，例如 `png_compression_warn_ratio` 默认 `0.90`，合法范围为 0–1。规则的实际覆盖范围见 [rule-coverage.md](rule-coverage.md)。
