# ATI

这是 [vcb-s/auto-torrent-inspection](https://github.com/vcb-s/auto-torrent-inspection) 的 Rust 复刻。核心检查逻辑不依赖 .NET，也不仅限于 Windows；桌面界面使用 native-windows-gui 封装的 Win32 原生控件和系统对话框。

## 功能

- 解析 bencode 和单/多文件 torrent，兼容 `name.utf-8`、声明编码和常见 GBK 老种子
- 展示 tracker 分层列表、comment/source、创建者、私有标记、piece size、SHA-1 info hash 和 magnet 链接
- 检查 VCB-S 风格命名、路径长度、组合/零宽字符、空文件、文件签名
- 检查 CUE 的 UTF-8/BOM 和音频文件引用
- 自动区分 EAC、XLD 与未知日志；校验 EAC 的 Rijndael-256 和 XLD 的完整性签名
- 提取 FLAC STREAMINFO，显示采样率、位深、压缩率与 Hi-Res 标记
- 提取 PNG 尺寸；分析 ASS 字体、未定义/未使用 Style 和 mod 标签
- 按大小+扩展名发现重复文件；本地深度扫描再以标准 CRC32 确认
- 比较两个 torrent 的文件树
- 人类可读报告及 `--json` 自动化输出

## 使用

```powershell
cargo build --release
# 双击 target\release\ati.exe 打开桌面界面，也可把目录/torrent 拖到窗口或 exe 上
target\release\ati-cli.exe "D:\path\to\release"
target\release\ati-cli.exe --json "D:\path\to\file.torrent"
target\release\ati-cli.exe compare old.torrent new.torrent
```

`ati.exe` 是 Windows GUI 子系统程序，双击不会创建控制台窗口；`ati-cli.exe` 是独立的控制台程序。CLI 检查发现严重问题时退出码为 `1`，输入/解析失败为 `2`，其余为 `0`。`--fast` 会跳过本地文件内容读取。

## 与原版的差异

Rust 版将 WinForms 表格重构为 native-windows-gui/Win32 报告窗口和 CLI/JSON 报告；`ati.exe` 是 Windows GUI 子系统程序，因此启动时不会弹出控制台。原版 UI 的直接删除文件、在线下载 torrent、自动覆写 CUE 等操作没有放进检查核心；它们属于有副作用的功能。字体文件内部 family-name 枚举暂未移植。

本项目沿用原项目 GPL-3.0-only 许可证。
