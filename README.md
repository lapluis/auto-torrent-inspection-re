# ATI

这是 [vcb-s/auto-torrent-inspection](https://github.com/vcb-s/auto-torrent-inspection) 的 Rust 复刻。核心检查逻辑不依赖 .NET，也不仅限于 Windows；桌面界面使用 native-windows-gui 封装的 Win32 原生控件和系统对话框。

## 功能

- 解析 bencode 和单/多文件 torrent，兼容 `name.utf-8`、声明编码和常见 GBK 老种子
- 展示 tracker 分层列表、comment/source、创建者、私有标记、piece size、SHA-1 info hash 和 magnet 链接
- 按现行制种规范检查 BitTorrent V1、完整路径排序、UTF-8 名称、public 标记、4/8/16 MiB 区块、版本化种子文件名以及 announce/Tracker 一致性
- 检查 VCB-S 风格命名、路径长度、组合/零宽字符、空文件、文件签名
- 检查 CUE 的 UTF-8 BOM、音频文件引用和 comment；仅被 CUE 引用的 FLAC/WavPack 按整轨处理
- 自动区分 EAC、XLD 与未知日志；校验 EAC 的 Rijndael-256 和 XLD 的完整性签名
- 解析 Matroska 轨道和章节，检查语言、Default、逐行扫描、章节起点/编号/语言，并核对文件名中的视频/音频格式与轨道数量
- 提取 FLAC STREAMINFO、PICTURE 与 Vorbis Comment，核对专辑 Hi-Res 声明；无对应 CUE 的 FLAC 按分轨检查嵌入封面
- MKA 文件名继承同目录同名 MKV，不再重复执行 MKV 文件名声明检查
- 检查专辑格式声明、Cover、禁止文件以及扫图扩展名、尺寸和连续编号
- 检查 ASS UTF-8 BOM、CRLF、Aegisub 隐私字段、字体、Style 和 mod 标签；解析 7Z/ZIP 内部 TTF/OTF 名称并报告缺失字体和错误打包层级
- 按大小+扩展名发现重复文件；本地深度扫描再以标准 CRC32 确认
- 检查正片/特典序号缺失、PNG 压缩率（可配置阈值）
- CUE 修复支持预览、显式保存及 .bak 备份
- 比较两个 torrent 的文件树（CLI 与桌面入口）
- 桌面检查在后台线程执行，状态栏显示枚举/逐文件/CRC 进度，可随时取消
- 人类可读报告及 `--json` 自动化输出
- 通过 TOML 配置规则开关、严重级别、命名表达式、允许列表和检查阈值

## 使用

```powershell
cargo build --release
# 双击 target\release\ati.exe 打开桌面界面，也可把目录/torrent 拖到窗口或 exe 上
target\release\ati-cli.exe "D:\path\to\release"
target\release\ati-cli.exe --json "D:\path\to\file.torrent"
target\release\ati-cli.exe --config .\my-rules.toml "D:\path\to\release"
target\release\ati-cli.exe check-config .\my-rules.toml
target\release\ati-cli.exe print-config > my-rules.toml
target\release\ati-cli.exe compare old.torrent new.torrent
```

`ati.exe` 是 Windows GUI 子系统程序，双击不会创建控制台窗口；`ati-cli.exe` 是独立的控制台程序。CLI 检查发现严重问题时退出码为 `1`，输入/解析失败为 `2`，其余为 `0`。`--fast` 会跳过本地文件内容读取。

## TOML 规则配置

完整默认配置位于 [`ati-rules.toml`](ati-rules.toml)。外部配置采用覆盖模式，只需填写需要改变的字段；其他字段会继承内置默认值。例如：

```toml
[limits]
max_path_chars = 200

[rules.invalid-name]
enabled = false
severity = "info"
```

CLI 使用 `--config <路径>` 显式选择配置，`check-config` 可在检查资源前验证配置，`print-config` 可导出当前版本的完整内置配置。桌面版依次查找 `ATI_RULES_CONFIG` 环境变量指定的文件、程序同目录的 `ati-rules.toml`，找不到时使用编译进程序的默认配置。未知字段、未知规则代码、非法正则表达式和不合理阈值会被拒绝。详细结构与扩展方式见 [`docs/rules-config.md`](docs/rules-config.md)。

## 与原版的差异

Rust 版将 WinForms 表格重构为 native-windows-gui/Win32 报告窗口和 CLI/JSON 报告；`ati.exe` 是 Windows GUI 子系统程序，因此启动时不会弹出控制台。原版 UI 的直接删除文件、在线下载 torrent、扫描时自动覆写 CUE 等操作没有放进检查核心；它们属于有副作用的功能。

MP4 的轨道级检查暂未内置；当前只检查其文件签名与命名。需要编码 Profile、色彩参数、精确帧率、音画同步、图像内容或假无损判定时，仍应配合 MPNG 和人工检查。详细边界见 [规则覆盖表](docs/rule-coverage.md)。

本项目沿用原项目 GPL-3.0-only 许可证。

## CUE 修复与功能对照

```powershell
ati-cli fix-cue "D:\release\Disc.cue"
ati-cli fix-cue --encoding shift_jis "D:\release\Disc.cue"
ati-cli fix-cue --encoding shift_jis --apply "D:\release\Disc.cue"
```

默认只预览；`--apply` 才保存 UTF-8 BOM 文本并创建不覆盖的 `.bak` 备份。旧编码需用 `--encoding` 指定。仅修复同目录、同主文件名且唯一匹配的音频引用；歧义、目录穿越和链接会被拒绝。桌面“修复 CUE…”提供预览确认，旧编码使用 CLI。

桌面“重复文件”与“对比种子…”为不同入口。完整移植状态及剩余缺口见 [旧版功能对照](docs/original-functionality.md)。