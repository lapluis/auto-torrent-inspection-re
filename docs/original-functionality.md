# 旧版与 Rust ATI 功能对照

核对日期：2026-10-21。依据本机旧版 C# 源码和新版 Rust 源码；“已实现”表示有实际检查/操作入口，不表示所有交互与原版一致。

状态说明：**已实现** 表示功能与入口均可用；**部分** 表示仅覆盖主要路径或交互弱于原版；**尚未移植** 表示 Rust 版没有对应入口。规范覆盖范围见 [rule-coverage.md](rule-coverage.md)，规则开关见 [rules-config.md](rules-config.md)。

| 功能 | 旧版实现 | Rust 状态与入口 |
|---|---|---|
| 目录、torrent、拖放输入 | Form1 | 已实现；单文件 torrent 也可解析 |
| tracker、comment/source、private、info hash、magnet | TorrentData | 已实现，报告/JSON 与 Tracker 窗口 |
| 命名、目录、路径长度、异常字符、空文件 | Description.* | 已实现，可通过 TOML 调整 |
| 正片/特典序号缺失 | FileOrderMissingInspection | 已实现 episode-numbering，按目录、组名、标题、类型分组；不推断最后一集 |
| 文件签名 | FileHeader | 已实现常见格式；签名字典并非完全一致 |
| FLAC 压缩率、Hi-Res、封面 | FlacData | 已实现，另有专辑格式、整轨/分轨规则 |
| PNG 位深、压缩率 | PngData | 已实现 PNG 压缩率与阈值；索引色不估算 |
| CUE 编码、引用检查 | CueCurer/EncodingDetector | 已实现检查；旧编码的自动识别置信度尚未等价移植 |
| CUE 修复 | CueFix | 已实现 CLI 预览/--apply 与 GUI 预览确认；保留 .bak；旧编码须显式指定 |
| LOG 签名 | LogChecker | 已实现 EAC，另支持 XLD |
| ASS 字体、Style、mod tag | AssCheck | 已实现；支持 7Z/ZIP 内字体名称读取、缺失字体和打包层级检查 |
| 重复文件 | FormFileDup | 已实现大小+扩展名候选及 CRC32；桌面“重复文件”入口 |
| 种子差异 | TreeViewForm | 已实现 CLI compare 与桌面“对比种子”入口 |
| 文件结构浏览 | TreeViewForm | 部分：目前文本清单，不是可展开树；大清单显示截断 |
| 分类/显示全部 | Form1 | 已实现，但原版编码置信度、独立日志窗口尚缺 |
| 本地文件右键打开/定位/删除 | Form1 | 尚未移植 |
| URL 下载种子 | Form1 | 尚未移植；当前输入是本地目录/文件 |
| WebP readme 生成 | btnWebP_Click | 尚未移植；原版存在处理函数，入口是否可见取决于原版逻辑 |
| 异步 CRC、取消/进度 | FormFileDup | 已实现；GUI 在后台线程检查，状态栏显示枚举、逐文件和 CRC 进度；检查期间“刷新”变为“取消检查”，取消后保留上一次报告 |

## 检查与修复边界

普通检查保持只读。CUE 修复只改变编码/BOM 和有唯一匹配的 FILE 音频引用，不清除注释或改写曲目。CLI 默认仅预览，--apply 才写入；GUI 保存前显示修改预览。已有备份、引用歧义或无法可靠解码时拒绝操作。

PNG 压缩率是文件大小与估算原始像素字节数之比，沿用旧版 0.99820 校正，仅作可能未充分压缩的提示，不代表图像质量。序号规则检测内部空缺和起始编号，不能判定真实总集数。

## 后续优先项

1. 大文件树和差异用可搜索窗口替代消息框。
2. 文件定位/打开、编码信息与日志展示。
3. URL 下载和 WebP readme 生成作为独立显式操作；删除功能需单独设计恢复机制。

MP4 轨道、精确色彩/帧率、音画同步、假无损等仍属扩展边界，不能列为旧版已具备但移植遗漏的功能。
