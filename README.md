# ATI

[Auto Torrent Inspection](https://github.com/vcb-s/auto-torrent-inspection) 的 Rust 复刻。用于检查 VCB-S 风格的发布目录与 BitTorrent 种子；核心检查不依赖 .NET，Windows 桌面界面使用 Win32 原生控件，同时提供 CLI 与 JSON 输出。

## 功能

### 种子与制种

- 解析单文件和多文件 torrent，分别核对主名称、UTF-8 别名和路径，报告字段冲突、重复路径及损坏的清单条目。旧编码可用于查看文件名，校验仍要求 UTF-8。
- 展示 Tracker 分层、comment/source、创建者、私有标记、piece size、SHA-1 info hash 与 magnet
- 检查 BitTorrent V1、完整路径排序（整份清单采用字节序或 TorrentUtilsR 分段自然排序）、UTF-8 名称、public 标记、4/8/16 MiB 区块、版本化种子文件名与 announce/Tracker 一致性

### 目录、媒体与字幕

- 检查 VCB-S 命名、从盘根开始计算的路径长度、组合字符、零宽字符、空文件和文件签名。
- 核对系列、季度、正片及特典的目录和编号。按规格汇总季度名与正片名的差异（`season-profile-mismatch`），单独提示混入的 OVA 或 OAD。快速检查和种子检查也会执行。
- 从 Matroska 轨道读取编码、位深和色度采样信息，与文件名中的画质、分辨率、音视频格式和音轨数交叉核对。区分常见裁边与分辨率冲突，检查每组章节的时间、编号和语言。
- 按同目录、完整基名配对 MKA 与 MKV、ASS 与视频。检查 ASS 的 UTF-8 BOM、CRLF、无用段、事件时间、样式、署名和扩展标签。
- 按季度核对实际显示文字所用的字体，处理 `\fn`、`\r` 和绘图模式。检查压缩包层级、重复文件、未用字体和 Unicode 字符覆盖，读取不完整时把无法核实的引用列入 `ass.unverified_fonts`。单个字体默认最多读取 128 MiB，可通过 `limits.max_font_mib` 调整。

### 专辑与扫图

- 按完整路径核对专辑日期、SPCD 编号、格式顺序、碟片层级、曲名和曲号。读取 FLAC、WavPack、MP3、AAC/M4A 信息，核对 Hi-Res 标记及整轨、分轨标签。
- 检查 CUE 编码、同目录 FILE 引用和 TRACK、TITLE、INDEX，包括时间范围。核对 LOG 文件名和位置，区分 EAC/XLD 签名无效与无法验证。
- 区分整轨外置 Cover.jpg、分轨嵌入封面和 Scans 扫图。检查图片类型、数量、短边和 JPEG 元数据，按专辑及 SHA-256 合并共用封面的重复报告。
- 检查扫图模板名、数字编号、分卷目录、画集 7Z 层级与存储方式、WebP 最大边和 PNG 压缩率。CRC32 仅对本地深度检查的同后缀同大小候选计算。

### 工作流

- 桌面检查在后台线程执行，状态栏显示枚举、逐文件和 CRC 进度，可随时取消
- 按相对路径和字节数比较新旧种子，两个版本号可识别时提示是否逐次递增
- CUE 修复支持预览、显式保存及 `.bak` 备份
- 本地文件支持“打开文件”（或双击）、资源管理器“定位文件”与主列表右键菜单（打开、定位、编码/内容、复制路径、复制检查结果）
- “编码 / 内容”展示 CUE、ASS、LOG 的编码证据、BOM、解码错误、换行计数与带行号正文；“检查日志”汇总全部诊断及文件信息，均可搜索和分页
- 人类可读报告与 `--json` 自动化输出
- 通过 TOML 调整规则开关、严重级别、命名表达式、允许列表和阈值

## 环境要求

- 构建需要 Rust 1.88 或更新版本（edition 2024）。
- 核心检查与 CLI 不依赖 .NET 或 Win32，桌面程序仅支持 Windows。
- 本地深度检查可选用 PATH 中的 `ffprobe`，用于读取 MP4 轨道和章节，补充 MKV、MP4 色彩、帧率和音画时间检查。未找到时会汇总提示未检查的项目。可用 `[media]` 下的 `use_ffprobe = false` 关闭。快速模式和种子检查不会启动外部程序。

## 安装与构建

```powershell
git clone https://github.com/lapluis/auto-torrent-inspection-re.git
cd auto-torrent-inspection-re
cargo build --release
```

构建产物：

- `target\release\ati.exe`：Windows 桌面程序（GUI 子系统，双击不创建控制台）
- `target\release\ati-cli.exe`：命令行程序

开发时可直接运行 `cargo run --release`（默认启动 `ati`）；运行 CLI 使用 `cargo run --release --bin ati-cli -- --help`。

## 快速开始

### 桌面程序

```powershell
target\release\ati.exe
target\release\ati.exe "D:\path\to\release"
```

也可以把目录或 `.torrent` 拖到窗口或 `ati.exe` 上。检查期间：

- 状态栏显示当前阶段与进度，“刷新”按钮变为“取消检查”
- 取消后保留上一次报告；拖入新的目录或种子会取消当前任务
- 左侧分类与“显示全部”用于筛选问题/文件列表
- “重复文件”“查看结构”“对比种子…”和“修复 CUE…”是独立操作
- 对比时先打开旧种子，再选择新种子。窗口显示新增、移除、大小变化和一致数量，可筛选全部差异或其中一类。大小变化只列一行（旧字节数 → 新字节数）。一致项只计数，同路径同大小不代表内容相同。改名按移除旧路径、新增新路径展示。比较使用 v1 文件清单（含混合种子）；纯 v2 或清单含重复路径时会提示无法比较。
- “查看结构”使用可调整大小的独立可展开目录树窗口（按需懒加载子节点、支持全部展开/折叠、按路径关键词过滤及底部完整路径复制）；种子差异使用可搜索、分页（每页 500 条）的独立窗口

本地文件操作需要先选择文件行；无问题文件可勾选“显示全部”。种子中的文件记录不关联磁盘路径，打开、定位和正文预览不可用。扫描期间文件操作暂时禁用。

“编码 / 内容”的正文读取当前磁盘文件，检查结论则来自上次完成的扫描。内置正文预览上限为 16 MiB，超出会明确提示使用“打开文件”，不会静默截断。无 BOM 的旧编码会自动评估 Shift_JIS / GBK / Big5 / EUC-JP / Windows-1252 / 无 BOM UTF-16 的置信度与备选编码；高/中置信度按推测编码预览，低置信度（如样本过短）回退 GBK 并明确标示“仅供参考”。CUE 写入修复仍要求显式 `--encoding`，并在报错时给出高/中置信度推测提示。

### 命令行

```powershell
target\release\ati-cli.exe "D:\path\to\release"
target\release\ati-cli.exe --json "D:\path\to\file.torrent"
target\release\ati-cli.exe --fast "D:\path\to\release"
target\release\ati-cli.exe --config .\my-rules.toml "D:\path\to\release"
```

| 命令 | 作用 |
|---|---|
| `ati-cli <目录\|种子.torrent>` | 检查目录或 torrent |
| `ati-cli --json <路径>` | 输出机器可读 JSON |
| `ati-cli --fast <路径>` | 本地目录仅做轻量检查，不读取文件内容 |
| `ati-cli compare <旧> <新>` | 依次输出新增、移除、大小变化，每类按路径排序，摘要含一致数量 |
| `ati-cli fix-cue [--encoding 编码] [--apply] <CUE>` | 预览/保存 CUE 修复 |
| `ati-cli check-config <规则.toml>` | 验证配置 |
| `ati-cli print-config` | 输出完整内置配置 |

退出码：`0` 未发现错误；`1` 发现 `error` 级问题；`2` 输入、解析或配置失败。`warning` 不影响退出码。

CUE 修复默认只预览；添加 `--apply` 才写入 UTF-8 BOM 文本并创建不覆盖的 `.bak` 备份。旧编码需用 `--encoding` 指定：

```powershell
target\release\ati-cli.exe fix-cue "D:\release\Disc.cue"
target\release\ati-cli.exe fix-cue --encoding shift_jis "D:\release\Disc.cue"
target\release\ati-cli.exe fix-cue --encoding shift_jis --apply "D:\release\Disc.cue"
```

桌面“修复 CUE…”会先显示修改预览，确认后才保存。

## 规则配置

完整默认配置位于 [`ati-rules.toml`](ati-rules.toml)。外部配置采用覆盖模式，只需写差异项；未知字段、未知规则代码、非法正则表达式和不合理阈值会被拒绝。

```toml
[limits]
max_path_chars = 200

[rules.invalid-name]
enabled = false
severity = "info"
```

加载顺序：

- CLI：`--config <路径>` 显式指定，否则使用内置配置
- 桌面版与库默认入口：`ATI_RULES_CONFIG` 环境变量 → 程序同目录的 `ati-rules.toml` → 编译内置配置
- `check-config` 验证配置；`print-config` 导出当前二进制的完整默认配置

> **Windows PowerShell 5.1 注意**：`print-config > my-rules.toml` 会写成 UTF-16，导致配置无法读取。请使用 `ati-cli print-config | Set-Content -Encoding utf8 my-rules.toml`，或在 `cmd.exe` 中重定向。

详细结构、区域说明和新增规则流程见 [`docs/rules-config.md`](docs/rules-config.md)。

## 文档

| 文档 | 内容 |
|---|---|
| [`docs/rule-coverage.md`](docs/rule-coverage.md) | 自动检查范围与仍需人工检查的项目 |
| [`docs/rules-config.md`](docs/rules-config.md) | TOML 配置结构、加载顺序与新增规则 |
| [`docs/original-functionality.md`](docs/original-functionality.md) | 与原版 C# ATI 的功能对照及剩余缺口 |

## 与原版的差异与边界

- 桌面界面从 WinForms 改为 Win32 原生控件；报告以列表窗口、CLI 和 JSON 呈现
- 原有界面的直接删除文件、URL 下载种子、扫描时自动覆写 CUE 等有副作用操作未放入检查核心；CUE 修复需要显式预览与保存
- “查看结构”使用 Win32 原生可展开目录树，按需懒加载子节点并支持路径过滤与目录大小/文件数聚合
- 本地文件打开/定位使用侧栏按钮、双击或主列表右键菜单；删除、URL 下载和 WebP readme 生成尚未移植

成品元数据可帮助定位画质标记、轨道延迟和时长异常。逐帧画面、实际音画同步、假无损、字幕渲染和例外情况仍需复核。详细范围见 [规则覆盖](docs/rule-coverage.md) 和 [旧版对照](docs/original-functionality.md)。

## 开发与测试

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

`tests/parity.rs` 覆盖旧版行为回归，`tests/collation.rs` 覆盖整理组规范样例与跨目录检查，其余单元测试位于各模块内。发布构建使用 LTO 与符号剥离。

## 项目结构

```text
src/
  main.rs              Windows 桌面入口
  cli.rs               ati-cli 入口
  gui.rs               主窗口与 Win32 事件调度
  gui/
    view_model.rs      列宽、分类、配色与文本格式化
    file_actions.rs    本地文件安全解析与 Shell 打开/定位
    search_window.rs   可搜索分页列表窗口（日志 / 详情 / 差异）
    tree_window.rs     可展开目录树窗口（懒加载 / 路径过滤）
  inspect.rs           检查调度、进度与取消控制
  inspect/
    audio.rs           音轨、专辑与 EAC/XLD 日志
    streams.rs         音频流和标签读取
    cue.rs / covers.rs CUE 与封面检查
    checks.rs          制种、命名、目录、签名、字体与图片检查
    duplicates.rs      重复文件预筛与 CRC32 校验
  torrent.rs / bencode.rs / torrent_diff.rs
  media.rs             轨道、规格与章节
  media/probe.rs       本地 ffprobe 读取
  naming.rs            季度、正片、特典和外挂文件
  ass.rs / font.rs     字幕与字体包
  eac_log.rs / xld_log.rs
  cue_repair.rs        CUE 预览与安全修复
  encoding.rs          文本编码识别、置信度评估与解码
  config.rs            规则配置
  layout.rs / model.rs / parity.rs / util.rs
tests/parity.rs / tests/collation.rs
docs/
examples/
ati-rules.toml
```

## 许可证

本项目沿用上游的 **GPL-3.0-only** 许可证，见 [`LICENSE`](LICENSE)。原项目：[vcb-s/auto-torrent-inspection](https://github.com/vcb-s/auto-torrent-inspection)。
