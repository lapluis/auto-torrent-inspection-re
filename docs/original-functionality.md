# 原版功能分析与 Rust 映射

## 输入模型

原版 `Form1` 接受多文件 `.torrent`、本地目录和拖入的 torrent URL。无论来源为何，数据最终都转换成：

```text
SeriesDir
└── SeasonDir
    └── DirDescription
        └── FileDescription
```

种子模式只具备清单信息；目录模式还可读取实际内容并执行深度检查。Rust 版保留这一区别，但将结果归一为 `Report`，桌面窗口、终端和 JSON 共用相同核心。

## 功能映射

| 原版功能 | 原版位置 | Rust 版 |
|---|---|---|
| bencode/torrent 解析 | `Objects/TorrentData.cs` | `src/bencode.rs`, `src/torrent.rs` |
| UTF-8 优先、GBK 等老种子名称 | BencodeNET + code pages | UTF-8/BOM + Windows code page 回退 |
| tracker 分层与默认列表比较 | `btnAnnounceList_Click` | 报告元数据和 `tracker-list` 告警 |
| comment/source/private/piece size | `TorrentData` | `TorrentMeta` |
| info hash、magnet | BencodeNET | 原始 info 字节 SHA-1 + URI 编码 |
| torrent 文件树 | `TreeViewForm` | `Report.files` / JSON |
| 两个 torrent 的树差异 | `GetDiffNode` | `ati compare` |
| VCB-S 命名与目录规则 | `Configuration.cs`, `Description.*` | 目录区域和常见发布名检查 |
| 路径长度、组合字符、空文件 | `BaseValidation` | 对应 error code |
| 文件签名与扩展名 | `FileHeader.cs` | 内置签名字典 |
| CUE 编码/BOM/引用匹配 | `EncodingDetector`, `CueCurer` | UTF-8/BOM 和 `FILE` 引用检查 |
| FLAC 压缩率、Hi-Res | `FlacData.cs` | STREAMINFO 解析 |
| PNG 压缩信息 | `PngData.cs` | IHDR 尺寸和位深 |
| ASS 字体、Style、mod tag | `AssCheck.cs` | `src/ass.rs` |
| 重复文件 | `FormFileDup.cs` | 大小+扩展名预筛、标准 CRC32 确认 |
| 显示全部/分类 | WinForms 控件 | 完整 JSON 文件清单 + issue 过滤能力 |
| 桌面操作 | WinForms | 零依赖 Win32 拖放报告窗口；独立 Windows 子系统 `ati.exe` |

## 有意不执行的副作用

检查核心不会删除文件、联网下载 torrent 或自动覆写 CUE。原版这些功能分别会直接删除用户文件、从 URL 写临时文件、生成 `.bak` 后改写文本；Rust 版保持检查器默认只读。

## 尚未移植

- EAC 私有签名算法的 `.log` 完整性验证。
- 从 TTF/OTF 内部读取所有本地化 family name，并与 ASS 字体集合核对。
- 原版禁用代码块中的 WebP readme 自动生成。

这些缺口不会影响 torrent 元数据、命名、文件树、CUE、签名、FLAC、PNG、ASS Style/tag 和重复文件检查。
