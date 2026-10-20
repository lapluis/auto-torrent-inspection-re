# VCB-S 规范自动检查覆盖

本表以 `VCB-S_Collation` master（审计基准 `2cb2036`）为依据。ATI 只将能够从发布目录、文件内容或 torrent 元数据稳定推导的规则自动化；来源许可、翻译质量、音画同步、假无损和目视质量不做武断判定。

| 范围 | 自动检查 | 仍需外部/人工检查 |
|---|---|---|
| 制种 | V1、完整路径排序、UTF-8、public、区块大小、版本号、Tracker 与 announce | 是否确由指定工具制作 |
| 目录与命名 | 系列/季度/文件基本结构，常见组标、画质与音画格式；Matroska 内容交叉验证 | 片名选择、特典分类语义、合作组约定 |
| MKV/MKA | CodecID、轨道语言、Default、逐行标记、分辨率、音频条数、章节起点/编号/语言；MKA 与同名 MKV 配对并继承其命名 | Codec Profile、色彩参数、精确帧率、同步与画面内容；MP4 轨道 |
| 字幕字体 | ASS UTF-8 BOM、CRLF、Garbage/Extradata、Style/tag；7Z/ZIP 内字体名称、缺失字体和目录层级 | 翻译、时轴、简繁内容和逐字缺字检查 |
| 专辑 | 目录格式与实际文件、Hi-Res 与 FLAC、基于 CUE 引用区分整轨/分轨、整轨 metadata、分轨嵌入封面、CUE、LOG、Cover、禁止杂项 | 曲目完整性、来源、假无损、降采样、多版本取舍 |
| 扫图 | JPG 扩展名、WebP 最大边、无意义名称连续编号、基本目录/归档约束 | 扫描/电子图来源类型、转码质量、视觉质量和修图判断 |

所有诊断都有稳定的 `code`，CLI `--json` 可供 CI 或后续 GUI 分类使用。`Error` 代表明确违反硬规则，`Warning` 表示规范允许例外或缺少足够上下文。CLI 在存在 `Error` 时退出码为 `1`，仅存在 `Warning` 时为 `0`。

规则开关、严重级别覆盖和阈值配置见 [rules-config.md](rules-config.md)；与原版 C# ATI 的移植状态见 [original-functionality.md](original-functionality.md)。
