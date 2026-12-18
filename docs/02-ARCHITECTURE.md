# 系统架构设计文档：本地音乐播放器

| 项目 | 内容 |
| --- | --- |
| 文档版本 | v1.0 |
| 撰写人 | 架构师 · 高见远（Gao） |
| 日期 | 2026-12-18 |
| 上游输入 | `docs/01-PRD.md` v1.0（产品经理 · 许清楚） |
| 阶段 | 设计阶段（本文档不含业务代码，仅含接口签名与 schema） |
| 目标平台 | Windows 10 1809+ / Windows 11（x64），架构上保留跨平台可能 |
| 版本核实时间 | **2026-12-18**，所有 crate / npm 版本号均通过 crates.io API、npm registry、docs.rs 实测核实，来源见 §13 |

> **本文档最重要的结论（先看这一段）**
>
> 1. 技术路线：**Tauri 2.13.1（Rust 内核 + WebView2）+ Vue 3.5 + Vite 8**。用户是 Java 全栈 + Vue2 背景，前端部分可直接复用经验；音频、扫描、存储全部在 Rust 侧，不受 Web 技术限制。
> 2. **用户无需安装 Rust、Node、VC++ 运行库或 WebView2**。成品由 GitHub Actions 云端编译，交付两个产物：**免安装绿色版 zip（双击即用）** 与 **NSIS 安装包（离线兜底 WebView2）**。
> 3. 零联网在架构层面三重保证：依赖树中不含任何 HTTP 客户端 + CSP 白名单不含任何外网源 + CI 静态检查阻断。
> 4. 性能基线逐条有对应技术手段（§8），其中"10 万首 < 3 分钟扫描"与"1 万行 ≥55FPS"是设计红线，实现时必须写基准测试。

---

## 1. 架构总览

### 1.1 分层架构图

```mermaid
graph TB
    subgraph Shell["桌面外壳层（Tauri 2.13.1 / wry / WebView2）"]
        WIN["主窗口 / 迷你窗口<br/>Window + WebviewWindow"]
        TRAY["系统托盘<br/>tauri::tray::TrayIcon"]
        HK["全局热键<br/>tauri-plugin-global-shortcut"]
        SI["单实例<br/>tauri-plugin-single-instance"]
        WS["窗口状态持久化<br/>tauri-plugin-window-state"]
        AS["开机自启<br/>tauri-plugin-autostart"]
        DLG["原生对话框<br/>tauri-plugin-dialog"]
        OPN["打开/定位文件<br/>tauri-plugin-opener"]
        PROTO["自定义协议 cover://<br/>register_uri_scheme_protocol"]
        FA["文件关联 + 右键菜单<br/>NSIS hook + CLI 参数"]
    end

    subgraph Web["表现层（Vue 3.5 + Vite 8，编译进 exe 静态资源）"]
        VIEWS["10 个视图<br/>Songs/Albums/Artists/Playlist/Search/NowPlaying/Settings..."]
        VLIST["虚拟滚动<br/>@tanstack/vue-virtual 3.14.3"]
        PINIA["Pinia 4.1 Store<br/>library/playback/playlist/search/settings/ui"]
        APIL["API 封装层<br/>src/api/*.ts（唯一 IPC 出口）"]
        THEME["主题系统<br/>CSS 变量 + data-theme"]
    end

    subgraph Cmd["命令层（Rust #[tauri::command]）"]
        C1["library_cmds"]
        C2["playback_cmds"]
        C3["playlist_cmds"]
        C4["search_cmds"]
        C5["settings_cmds"]
        C6["system_cmds"]
    end

    subgraph Core["核心领域层（Rust，纯逻辑，可单测）"]
        subgraph Lib["音乐库"]
            SCAN["Scanner 扫描编排"]
            WALK["Walker 目录遍历"]
            TAG["Tagger 标签读写"]
            NORM["TagNormalizer 编码修复"]
            COVER["CoverStore 封面缓存"]
            WATCH["Watcher 文件监控"]
            DUP["Dedupe / Missing / Lrc"]
        end
        subgraph Aud["播放引擎"]
            ENG["PlaybackEngine"]
            QUEUE["Queue + PlayMode"]
            DEC["Decoder 抽象<br/>symphonia / ape-decoder"]
            DSP["DspChain<br/>EQ10/Resample/Stretch/Gain/Limiter"]
            BE["AudioBackend 抽象<br/>cpal / wasapi"]
            POS["PositionEstimator"]
        end
    end

    subgraph Data["数据层"]
        DB["SQLite（rusqlite 0.44 bundled，含 FTS5）<br/>WAL + 读池 + 单写线程"]
        FS["本地文件系统<br/>音频文件 / .lrc / cover.jpg"]
        CACHE["封面磁盘缓存<br/>%LOCALAPPDATA%/&lt;App&gt;/covers/"]
    end

    WIN --> Web
    Web --> APIL
    APIL -->|invoke / Channel| Cmd
    Cmd --> Core
    Core --> Data
    TRAY --> ENG
    HK --> ENG
    PROTO --> COVER
    FA --> SI
    Core -.->|Event Bus| Web

    style Shell fill:#181818,stroke:#1DB954,color:#fff
    style Web fill:#1f2937,stroke:#1DB954,color:#fff
    style Cmd fill:#1f2937,stroke:#4b5563,color:#fff
    style Core fill:#111827,stroke:#1DB954,color:#fff
    style Data fill:#111827,stroke:#4b5563,color:#fff
```

### 1.2 模块职责边界

| 层 | 职责 | 禁止做的事 |
| --- | --- | --- |
| 表现层（Vue） | 渲染、交互、虚拟滚动、主题、快捷键绑定（应用内） | 不得直接访问文件系统；不得绕过 `src/api/*.ts` 调 `invoke`；不得缓存全量曲库 |
| 命令层（Rust） | 参数校验、DTO 转换、错误映射、事件广播 | 不得写业务逻辑；不得长时间阻塞（>50ms 必须异步） |
| 核心领域层 | 扫描、标签、播放、DSP、队列、封面、监控 | 不得依赖 Tauri 类型（便于单测与将来跨平台） |
| 数据层 | SQLite 事务、文件 IO、封面磁盘缓存 | 不得把二进制图片塞进 SQLite 或常驻内存 |

### 1.3 关键设计决策（先定这些，其余都好办）

| 编号 | 决策 | 理由 |
| --- | --- | --- |
| D1 | **前端永不持有全量曲库**。列表用"服务端视图 + 游标分页 + 前端滑动窗口（≤2000 行）" | 10 万行 JSON 一次性过 IPC 会让 WebView2 主线程 `JSON.stringify` 卡死数百毫秒并吃掉 100MB+ 内存，直接违反 300MB 基线 |
| D2 | **输出音频流全程常驻，切换歌曲只换数据源，不重建流** | 重建 WASAPI 流有 80~150ms 设备启动开销，是"播放启动 <300ms"和"拖动 200ms 出声"的最大敌人 |
| D3 | **解码在独立线程，音频回调只做 DSP + 拷贝**，通过无锁 ring buffer 解耦 | 音频回调必须实时（<3ms），任何锁竞争/IO 都会爆音 |
| D4 | **单写线程 + WAL + 读连接池** | SQLite 单写者最优；WAL 让扫描写入与 UI 查询并发不阻塞 |
| D5 | **封面只落盘，不入库、不常驻内存**；Rust 侧 LRU 上限 64MB | 10 万首 × 缩略图常驻内存 = 数十 GB，直接爆 300MB 基线 |
| D6 | **播放位置用"墙钟锚点 + 延迟补偿"估算，不每帧回调** | 空闲 CPU <1% 要求下，250ms 一次事件足够驱动进度条与歌词 |
| D7 | **搜索走 FTS5 trigram**（bundled SQLite 自带 FTS5，无需外部库） | 中文无空格分词，trigram 天然支持任意子串匹配；10 万行 <50ms |
| D8 | **Tauri 2.13.1 而非 3.0.0-alpha** | 3.x 仍是 alpha（2026-12-13 发布 alpha.7），插件生态尚未跟上；2.13.1 是稳定线最新版 |
| D9 | **MSVC 目标 + `-C target-feature=+crt-static`** | 静态链接 CRT，用户机器无需安装 VC++ 运行库（这是"双击即用"最常被忽略的坑） |
| D10 | **绿色版 zip 与安装包双产物** | 绿色版满足"双击即用"；安装包负责文件关联、右键菜单、开机自启与 WebView2 离线兜底 |

---

## 2. 技术选型结论表

> 版本核实时间 2026-12-18。来源：crates.io API（`/api/v1/crates/<name>`）、npm registry（`/registry.npmjs.org/<pkg>/latest`）、docs.rs。

### 2.1 GUI 框架

| 维度 | **Tauri 2.13.1（推荐）** | iced 0.14.0 | egui 0.38.1 | Slint 1.19.1 | gpui 0.3.0 |
| --- | --- | --- | --- | --- | --- |
| Windows 成熟度 | 高（wry + WebView2，官方一线平台） | 中 | 中 | 中高 | 低（Zed 自用，Windows 支持新） |
| 界面质感上限 | **最高**（完整 CSS/动画/字体渲染，对标 Spotify 无压力） | 中（自绘控件，风格偏"极简工具"） | 低（立即模式，风格偏调试器） | 中高（自绘，可做精致 UI 但需大量自定义） | 高（GPU 加速，Zed 质感） |
| 1 万行虚拟滚动 | **易**（`@tanstack/vue-virtual` 成熟方案） | 需自建（`scrollable` + 手动虚拟化） | 需自建（`ScrollArea::vertical().show_rows` 可用） | `ListView` 支持虚拟化 | 需自建 |
| 托盘 | 内置 `tauri::tray` | 无官方，需 `tray-icon` 自行集成 | 无官方 | 无官方 | 无官方 |
| 全局热键 | 官方插件 `tauri-plugin-global-shortcut` 2.4.1 | 无 | 无 | 无 | 无 |
| 文件关联 | `bundle.fileAssociations` + NSIS hook | 需手写注册表 | 需手写注册表 | 需手写注册表 | 需手写注册表 |
| 拖拽导入 | 内置 `DragDropEvent`（含 `paths`） | 需自研 | 需自研 | 需自研 | 需自研 |
| 内存占用 | 中（WebView2 进程 ~80-150MB） | 低（~40MB） | 低（~40MB） | 低（~30MB） | 中 |
| 打包体积 | 小（exe ~15-25MB，不含浏览器内核） | 极小（~8MB） | 极小（~8MB） | 极小（~10MB） | 中 |
| 免安装直接运行 | **是**（绿色版 zip） | 是 | 是 | 是 | 是 |
| 团队技能复用 | **Vue 经验直接复用**（用户是 Vue2 背景，Vue3 迁移成本低） | 需学 Elm 架构 | 需学立即模式 | 需学 Slint 声明式 + `.slint` 文件 | 需学 gpui（文档少） |

**结论：Tauri 2.13.1 + Vue 3.5。**

**选择理由（按权重排序）：**
1. **界面质感是 PRD 的显式要求**（"体验对标网易云音乐/Spotify"）。CSS 生态（渐变、阴影、滚动条定制、字体回退、CSS 变量主题）是唯一能在合理工期内达到该质感的技术。
2. **桌面能力齐全且官方维护**：托盘、全局热键、窗口状态、单实例、文件关联、拖拽、对话框全部有官方实现，不需要自己写 Win32。
3. **用户技能复用**：Vue 3 相对 Vue 2 的迁移成本对 3 年经验的全栈工程师约 1-2 天，而 iced/gpui 需要从零建立心智模型。
4. **虚拟滚动生态成熟**：`@tanstack/vue-virtual` 3.14.3 是 headless 方案，配合"服务端视图 + 游标分页"能稳定跑 55FPS。

**风险与缓解：**

| 风险 | 等级 | 缓解措施 |
| --- | --- | --- |
| WebView2 运行时缺失（全新 Win10、Win Server、LTSC） | 中 | ① Win11 预装、Win10 1803+ 装 2022-11 更新后预装（已核实，见 §13）；② 安装包用 `webviewInstallMode: offlineInstaller` 内嵌离线安装器兜底；③ 启动时检测，缺失则弹出**本地**提示页（不联网下载）说明如何手动安装 |
| 内存基线 300MB 紧张 | 中 | 封面 LRU 硬上限 64MB；前端滑动窗口 ≤2000 行；WebView2 禁用 GPU 进程冗余；`cargo build --release` + `opt-level = "z"` 对体积敏感模块；用任务管理器实测并写进验收 |
| WebView2 版本差异导致 CSS 渲染不一致 | 低 | 只用 Win10 1809 对应的 Chromium 88+ 已支持的 CSS 特性；不用 `:has()`/`container queries` 等新特性（避免老 WebView2 白屏） |
| Tauri 3.0 发布后 2.x 维护周期 | 低 | 锁 `tauri = "=2.13.1"`；2.x 是长期稳定线；3.x 稳定后再评估迁移 |
| IPC 序列化开销 | 中 | 大数据量一律分页；进度用 `Channel`；二进制用 `InvokeResponseBody::Raw` |

### 2.2 音频播放后端

| 方案 | 结论 | 说明 |
| --- | --- | --- |
| **cpal 0.18.2 直连 + 自研管线（推荐）** | ✅ 采用 | 我们需要 10 段 EQ、变速不变调、响度归一化、精确 seek、200ms 恢复出声。rodio 的 `Source` trait 抽象会妨碍这些（它的 `Speed` 是**变调**的变速，没有 EQ，没有不变调拉伸）。自研管线 = `symphonia 解码 → ring buffer → DspChain → cpal 回调`，完全可控 |
| rodio 0.23.0 | ⛔ 不采用（备选） | 有 `BltFilter`/`Amplify`/`Limit`/`AutomaticGainControl`，但**没有多段 EQ、没有不变调变速**；且 `try_seek` 依赖底层 decoder，seek 后 buffer 行为不可控。**仅作为自研管线出问题时的一周内回退方案**（回退后 EQ/变速降级为 P2） |
| 直接 WASAPI（`wasapi` 0.28.0） | 🔶 作为**第二后端**（P2-05） | cpal 0.18.2 **无法**请求 WASAPI 独占模式 / RAW 模式（社区已知限制，见 §13 引用）。为满足 P2-05"独占模式"，在 `AudioBackend` trait 下增加 `WasapiBackend`，仅在用户显式开启"独占输出"时启用 |

**"播放启动延迟 <300ms"如何满足：**
- 输出流常驻（D2），切歌零设备开销；
- 解码线程在独立线程中 `open + 预读 4 个 packet`（约 100ms 音频），填满 ring buffer 后才 `stream.play()`；
- 播放前不做全文件扫描；`symphonia` 的 `MediaSourceStream` 用 `BufReader`（64KB buffer）而非 mmap；
- 标签/封面读取已在扫描期完成，播放期只查 SQLite 主键（<1ms）。

**"拖动进度 200ms 内恢复出声"如何满足：**
- `SeekMode::Accurate` 落到关键帧后，解码线程立即预读 2~3 个 packet；
- 输出流不重建，只做 10ms 淡出 → 换源 → 10ms 淡入（避免爆音）；
- DSP 状态（biquad 延迟线、resampler、stretcher）同步重置，避免残留爆音；
- 若目标位置在文件尾或 seek 失败，回退到 `SeekMode::Coarse` 再试一次，仍失败则保持原位置并提示。

**10 段均衡器**：自研 `Equalizer` = 10 个 RBJ peaking biquad（中心频率 31/62/125/250/500/1k/2k/4k/8k/16k Hz，Q≈1.414），逐样本双二阶 Direct Form I。参数变更时用 20ms 线性插值过渡，避免突变。8 个预设 + 自定义保存到 `settings`。

**变速不变调（0.5x–2.0x）**：**`wsola` 0.3.0**（MIT，纯 Rust，无 C 依赖，流式 API，MSRV 1.87）。备选 `timestretch` 0.17.0（MIT，原生支持 host-driven streaming）。**明确不用 `rubberband` 0.1.7**——它是 GPL-2.0-or-later，会污染整个产品的许可。

**响度归一化**：`ebur128` 0.1.11 测量曲目 integrated LUFS（扫描期后台算，存 `track.loudness_lufs`），播放期按 `gain_db = target(-14 LUFS) - track_lufs` 施加静态增益，再过 `Limiter` 防削波。**不做实时 AGC**（会破坏动态且耗 CPU）。

**重采样**：`rubato` 5.1.1（异步重采样，FFT 实现）。当文件采样率 ≠ 设备采样率时启用（44.1k 文件 → 48k 设备是常见场景）。

### 2.3 音频解码

| 格式 | 方案 | 状态 |
| --- | --- | --- |
| MP3 | symphonia 0.6.1 feature `mp3` | ✅ |
| FLAC | symphonia feature `flac` | ✅ |
| WAV | symphonia feature `wav` + `pcm` | ✅ |
| OGG Vorbis | symphonia feature `ogg` + `vorbis` | ✅ |
| M4A (AAC/ALAC) | symphonia feature `isomp4` + `aac` + `alac` | ✅ |
| **APE (Monkey's Audio)** | **`ape-decoder` 0.3.2**（MIT/Apache-2.0，纯 Rust，2026-03 发布） | ⚠️ **待验证** |

**symphonia 0.6.1 覆盖与缺口（已核实 feature 列表）：**
- 默认 feature 只含 `adpcm / all-meta / flac / mkv / ogg / opt-simd / pcm / vorbis / wav`。**`mp3`、`aac`、`alac`、`isomp4` 都不是默认开启的**，必须在 Cargo.toml 显式开启（这是最常见的踩坑点）。
- **symphonia 的 `ape` feature 只是"APE 元数据"（`symphonia-metadata/ape`），不是 APE 音频解码。** symphonia 无法解码 APE 音频流。
- 备选 APE 解码器：`oxideav-ape` 0.0.5（MIT，声称 byte-exact，MSRV 1.95，2026-11 发布）。若 `ape-decoder` 实测不稳，换它。

**APE 处理策略（P1，PRD Q3）：**
1. 扫描期：**能读标签**（lofty 支持 APE 标签），**能读时长**（用 `ape-decoder` 探测）；
2. 播放期：走 `Decoder` trait 的 `ApeDecoderAdapter`；
3. 若两个 APE 库都失败：**降级为"可入库、可浏览、不可播放"**，UI 显示明确标识与"格式不支持"提示，绝不静默失败；
4. 验收前必须用 ≥20 个真实 APE 样本（含 3.99/3.97 不同压缩级别）实测。

### 2.4 元数据读写

**`lofty` 0.26.0 够用。** 已核实其格式覆盖：MP3（ID3v2/ID3v1/APE/Lyrics3）、FLAC（Vorbis Comments + ID3v2 只读）、MP4（iTunes ilst）、Ogg Vorbis/Opus/Speex、WAV（ID3v2 + RIFF INFO）、APE、MPC、WavPack、AIFF、DSF/DFF。P1-02"写回标签"覆盖 MP3/FLAC/M4A/OGG/WAV。

**关键性能点（已核实）：** 扫描时用 `ParseOptions::new().read_cover_art(false)` 跳过内嵌封面解析，可显著提速（社区实测为最大单项开销）。封面走独立的 `CoverStore` 按需提取。

**中文标签乱码（GBK / ID3v1）处理方案 —— 这是 PRD P0-03 的硬验收点：**

问题根源：ID3v1 规范只定义 ISO-8859-1；国内老文件把 GBK 字节直接写进去。lofty 按规范解码成 Latin-1 字符串，于是"周杰伦"变成"å\x91¨æ\x9d°ä¼¦"这类 mojibake。

**算法（`TagNormalizer::fix_mojibake`）：**
```
输入：lofty 返回的 String s
1. 若 s 全部字符码点 < 0x80（纯 ASCII）→ 直接返回
2. 若 s 是合法 UTF-8 且含 CJK 码点 → 直接返回（ID3v2.4 / Vorbis / MP4 正常文件）
3. 否则（码点均在 U+0080..U+00FF，即 Latin-1 映射）：
   a. bytes = s.chars().map(|c| c as u8).collect()   // 还原原始字节
   b. 依次尝试 GB18030 → GBK → Big5（encoding_rs 0.8.44）
   c. 若某编码解码后无 U+FFFD 替换符，且 CJK 码点占比 > 30% → 采用该结果
   d. 否则保留原字符串，标记 track.tag_encoding_uncertain = 1
4. 记录 track.tag_encoding = 'gb18030' | 'gbk' | 'big5' | 'utf8' | 'raw'，供"手动修复"UI 使用
```

**兜底：** UI 提供"手动指定编码"入口（编辑信息页），用户可对单首/批量文件强制按某编码重解码，并可选择"写回文件"（把修复结果以 UTF-8 写回 ID3v2.4，彻底根治）。

**同时处理：** 标签缺失回退显示文件名（去掉扩展名）；`title_sort` / `artist.name_sort` 生成规则 = 去前缀（"The "/"A "/"第N章"）+ 转小写；`name_pinyin` 用轻量拼音首字母表（内置常量表，不引入 jieba，避免 100 万字典拖慢启动）。

### 2.5 存储与检索

| 项 | 选型 | 理由 |
| --- | --- | --- |
| SQLite 绑定 | **`rusqlite` 0.44.0，feature `bundled`** | bundled 用 `cc` 从源码编译 SQLite，**已核实 `libsqlite3-sys` 默认加 `-DSQLITE_ENABLE_FTS5`**，FTS5 零额外依赖可用；不依赖用户机器上的系统 SQLite |
| 连接管理 | **自建读连接池（4 个）+ 单写线程** | `r2d2_sqlite` 0.38.0 与 rusqlite 0.44 的版本匹配需实测（**待验证**）；自建池 <40 行代码，零依赖风险 |
| 全文索引 | **FTS5 + `tokenize='trigram'`** | trigram 是 SQLite 内置 tokenizer，无需 ICU / jieba / 可加载扩展；中文任意子串可匹配；10 万行实测应在 50ms 内 |
| 封面 | **磁盘文件缓存 + Rust 侧 moka 0.12.16 LRU（上限 64MB）** | 不入库、不常驻 |

**10 万首规模 schema 设计要点（详见 §4）：**
1. **反范式冗余计数**：`album.track_count`、`album.duration_ms`、`artist.track_count` 由触发器/写事务维护，避免列表页 `COUNT(*)` 全表扫描。
2. **所有排序字段建索引**：`title_sort`、`album.title_sort`、`artist.name_sort`、`track.added_at`，且列表查询一律走索引覆盖。
3. **列表分页用 keyset 游标**（`WHERE (sort_key, id) > (?, ?)`），不用 `OFFSET`（10 万行 `OFFSET 90000` 要扫 9 万行）。
4. **PRAGMA 调优**：`journal_mode=WAL`、`synchronous=NORMAL`、`cache_size=-64000`（64MB）、`temp_store=MEMORY`、`mmap_size=268435456`、`foreign_keys=ON`、`busy_timeout=5000`。
5. **写事务批量提交**：扫描期每 500 行一个事务，10 万行 = 200 次 fsync，比逐行快 2 个数量级。
6. **FTS5 只索引必要列**（`title`/`artist`/`album`/`file_name`），`track_id UNINDEXED`，避免索引膨胀。

### 2.6 扫描管线

| 组件 | 选型 | 说明 |
| --- | --- | --- |
| 目录遍历 | **`walkdir` 3.1.1** | 单线程流式遍历，10 万文件元数据 stat 约 2-4 秒（NVMe），足够。**不用 `jwalk`**（0.9.0 已标注 "Use dua-core instead"，维护状态不明） |
| 并行解析 | **`rayon` 1.12.0** | `par_iter` + `with_min_len(512)`，线程数 = `min(num_cpus, 8)` |
| 文件监控 | **`notify` 9.0.0 + `notify-debouncer-full` 0.8.0** | Windows 走 `ReadDirectoryChangesW`；debouncer 500ms 去抖并按 path 聚合 |
| 取消 | `AtomicBool` + `crossbeam-channel` 0.5.17 | 扫描可随时取消，UI 立即响应 |

**"10 万首 < 3 分钟（8 线程）"预算分解：**

| 阶段 | 预算 | 依据 |
| --- | --- | --- |
| 目录遍历 + stat | 5s | walkdir 单线程，NVMe，10 万文件 |
| 读现有索引做 diff | 1s | 单次 `SELECT path,size,mtime`，10 万行 ≈ 8MB 内存 |
| 并行标签解析 | **90s** | lofty `read_cover_art(false)` 单文件 ≈ 1-3ms；10 万 × 2ms / 8 线程 ≈ 25s；留 3.6 倍余量给冷缓存/大文件 |
| 封面提取（后台，可延后） | 不计入 | 独立低优先级任务，扫描"完成"后继续；只对每专辑首轨提取一次 |
| 批量写入 + FTS | 20s | 200 个事务，prepared statement 复用 |
| optimize | 5s | `PRAGMA optimize` + FTS merge |
| **合计** | **≈ 121s** | < 180s，余量 59s |

**增量扫描：** 索引表存 `(path, size, mtime)`。判定规则：`size` 或 `mtime` 变化 → 重新解析；未变化 → 跳过（不 stat 内容）。删除的文件标记 `status=1(missing)` 而非直接删除（保留歌单/收藏关系，P1-08）。

### 2.7 前后端通信（IPC）

**核心原则：绝不一次性传 10 万条 JSON。**

| 场景 | 策略 |
| --- | --- |
| 歌曲列表 | **服务端视图 + keyset 游标分页**。`open_view(ViewSpec) → viewId`；`query_view(viewId, cursor, limit=200) → Page{rows, next_cursor, total}`。前端维护 ≤2000 行滑动窗口，虚拟滚动 `count` 来自 `total` |
| 专辑/艺术家网格 | 同上，`limit=100`，按 `title_sort` 游标 |
| 播放位置/进度 | **Rust → 前端事件**，250ms 一次（仅播放中），不请求-响应 |
| 扫描进度 | **`tauri::ipc::Channel`**，节流 100ms |
| 封面图片 | **自定义协议 `cover://localhost/<key>`**（Windows 实际是 `http://cover.localhost/<key>`），走 `register_uri_scheme_protocol`，**完全不经过 IPC**。前端 `<img :src="convertFileSrc(key, 'cover')">` |
| 歌词文本 | 单次 invoke，文本 < 100KB，走 JSON |
| 搜索结果 | 单次 invoke，`limit ≤ 200`，走 JSON |
| 二进制大对象 | `tauri::ipc::Response::new(bytes)`（`InvokeResponseBody::Raw`，前端收到 `ArrayBuffer`） |

**滑动窗口设计（前端 `libraryStore`）：**
```
windowStart, windowRows[≤2000]
虚拟滚动需要 [a, b) 区间 → 若不在窗口内 → 请求 page(cursor_nearest_to_a, 200)
→ 收到后替换窗口（若窗口超 2000 行，丢弃离视口最远的一侧）
→ 快速拖动滚动条时：只保留视口附近数据，丢弃中间未命中的请求（seq 校验）
```

**命令清单见 §5.3。**

### 2.8 打包与分发

| 项 | 结论 |
| --- | --- |
| 产物 1 | **免安装绿色版**：`local-music-player-<ver>-windows-x64-portable.zip`，内含 `LocalMusicPlayer.exe`（约 18-25MB）+ `使用说明.txt`。**双击即用** |
| 产物 2 | **NSIS 安装包**：`LocalMusicPlayer-<ver>-x64-setup.exe`（约 140MB，含 WebView2 离线安装器）。负责文件关联、右键菜单、开机自启、开始菜单、卸载 |
| 编译目标 | `x86_64-pc-windows-msvc` |
| CRT | **`RUSTFLAGS="-C target-feature=+crt-static"`**（静态链接 CRT，用户无需装 VC++ 运行库） |
| WebView2 兜底 | 安装包 `webviewInstallMode: { "type": "offlineInstaller" }`（+127MB，**安装过程完全不需要联网**）。绿色版依赖系统预装（Win11 预装 / Win10 1803+ 2022-11 更新后预装），启动时检测，缺失则弹本地提示 |
| 代码签名 | **默认不签名**（个人项目无 OV/EV 证书）。交付时附 `使用说明.txt` 写清 SmartScreen 放行步骤 |
| 体积目标 | 绿色版 exe ≤ 25MB；安装包 ≤ 150MB |
| 构建环境 | **GitHub Actions `windows-latest`**（云端编译，用户机器零工具链） |

**SmartScreen 拦截的用户指引（写进 `使用说明.txt`）：**
> 首次运行时 Windows 可能提示"Windows 已保护你的电脑 / 未知发布者"。这是因为本程序未购买商业代码签名证书。
> 放行方法：点击 **"更多信息"** → 点击 **"仍要运行"**。
> 若浏览器拦截下载：在下载记录中选择"保留"。
> 若文件被标记为"来自其他计算机"：右键文件 → 属性 → 勾选"解除锁定" → 确定。
> （Windows 11 的"智能应用控制"若开启，可能阻止未签名程序，需在"设置 → 隐私和安全性 → Windows 安全中心 → 应用和浏览器控制"中临时关闭。）

**未来可选：** 购买 OV 代码签名证书（约 ¥1500-3000/年）后，SmartScreen 仍需累积下载信誉才不再提示；EV 证书可立即通过。列为 P2。

### 2.9 零联网保证（架构级三重）

| 层 | 手段 | 验证方式 |
| --- | --- | --- |
| **依赖层** | 依赖树中**不含任何 HTTP 客户端**。已核实 tauri 2.13.1 的 `reqwest` 依赖仅在 `cfg(any(target_os="android", all(target_vendor="apple", not(target_os="macos"))))` 目标下启用，**Windows 目标不会编译它**。禁止引入 `tauri-plugin-http`、`tauri-plugin-updater`、`reqwest`、`hyper`、`ureq`、`curl`、`tokio-tungstenite`、`awc`、`surf` | CI 执行 `cargo tree -e normal --target x86_64-pc-windows-msvc \| grep -Ei "reqwest\|hyper\|ureq\|curl\|tungstenite\|awc\|surf"` 必须**无输出** |
| **运行时（WebView）** | CSP 严格白名单，**不含任何 `http:`/`https:` 外部源**：<br/>`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' cover: http://cover.localhost data: blob:; connect-src ipc: http://ipc.localhost; media-src 'self' blob:; font-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'` | 抓包验证（见下） |
| **构建期** | `cargo-deny` 0.22.3 的 `[bans]` 段显式 `deny` 上述 crate；`scripts/check-offline.mjs` 在 CI 中扫描 `Cargo.lock` + `package.json` + 源码中的 `fetch(`/`XMLHttpRequest`/`WebSocket`/`http://`/`https://` 字面量（排除注释与本地 `http://ipc.localhost` / `http://cover.localhost`） | CI 失败即阻断合并 |

**验收方式（PRD 成功标准第 4 条）：**
1. 启动应用，播放音乐，遍历所有页面；
2. 用 Wireshark 抓 `LocalMusicPlayer.exe` 与所有 `msedgewebview2.exe` 子进程的流量，过滤 `!(ip.dst == 127.0.0.1 || ip.dst == ::1)`；
3. **必须零包**（WebView2 自身的后台 Edge 更新服务进程不计入，但需在报告中说明）。

---

## 3. 目录结构与文件清单

> 标注 `[P0]` / `[P1]` 表示该文件主要服务于哪个优先级。所有路径相对仓库根。

### 3.1 仓库根

| 路径 | 职责 |
| --- | --- |
| `package.json` | 前端依赖与脚本（`dev`/`build`/`typecheck`/`tauri`）。**版本号唯一来源** |
| `pnpm-lock.yaml` | 前端依赖锁文件（CI 用 `--frozen-lockfile`） |
| `tsconfig.json` / `tsconfig.node.json` | TS 配置（`strict: true`） |
| `vite.config.ts` | Vite 8 配置，`build.outDir = dist`，`clearScreen: false`，`server.port = 1420` |
| `index.html` | 前端入口 HTML |
| `.gitignore` | 忽略 `node_modules`/`dist`/`src-tauri/target` |
| `README.md` | 项目说明、构建方式、架构索引 |
| `docs/01-PRD.md` | 上游 PRD |
| `docs/02-ARCHITECTURE.md` | 本文档 |
| `docs/class-diagram.mermaid` | 类图（§4.3 的独立文件） |
| `docs/sequence-diagram.mermaid` | 时序图（§6 的独立文件） |
| `.github/workflows/ci.yml` | PR 检查：typecheck、cargo check/test、clippy、fmt、离线检查 |
| `.github/workflows/release.yml` | tag 触发：云端编译 + 打包 + 上传 Release 产物 |
| `scripts/build-portable.mjs` | 从 `target/release` 组装绿色版 zip |
| `scripts/check-offline.mjs` | 零联网静态检查 |
| `scripts/gen-icons.mjs` | 从单张 PNG 生成各尺寸图标 |

### 3.2 前端 `src/`（Vue 3.5 + TypeScript）

| 路径 | 职责 |
| --- | --- |
| `src/main.ts` | 应用引导：创建 app、挂 Pinia、挂 router、注册全局快捷键、启动事件监听 |
| `src/App.vue` | 根组件：MainLayout + 全局 Toast/Modal 容器 |
| `src/styles/tokens.css` | 设计 token（颜色/间距/圆角/字号 CSS 变量） |
| `src/styles/base.css` | 全局基础样式、滚动条定制、字体栈 |
| `src/styles/themes.css` | `[data-theme="dark"]` / `[data-theme="light"]` 变量覆盖 |
| `src/router/index.ts` | 路由表（10 个视图，懒加载） |
| `src/types/models.ts` | 与 Rust DTO 一一对应的 TS 类型 |
| `src/types/ipc.ts` | 命令名常量与参数/返回值类型映射 |
| `src/api/ipc.ts` | **唯一 IPC 出口**：`invoke` 封装、错误归一化、超时、seq 取消 |
| `src/api/library.ts` | 库相关命令封装（视图、分页、文件夹、扫描、标签、封面） |
| `src/api/playback.ts` | 播放相关命令封装 |
| `src/api/playlist.ts` | 歌单命令封装 |
| `src/api/search.ts` | 搜索命令封装 |
| `src/api/settings.ts` | 设置命令封装 |
| `src/api/events.ts` | 事件订阅（`playback://*`、`scan://*`、`library://changed`、`tray://*`） |
| `src/stores/library.ts` | 库状态：当前视图、滑动窗口、总数、扫描进度 |
| `src/stores/playback.ts` | 播放状态：当前曲目、位置、队列快照、模式、音量 |
| `src/stores/playlist.ts` | 歌单列表与详情 |
| `src/stores/search.ts` | 搜索状态（debounce + seq 取消） |
| `src/stores/settings.ts` | 设置状态（主题、快捷键、均衡器、播放偏好） |
| `src/stores/ui.ts` | UI 状态：抽屉 Tab、迷你模式、全屏、Toast、Modal |
| `src/composables/useVirtualList.ts` | 基于 `@tanstack/vue-virtual` 的封装，对接滑动窗口数据源 |
| `src/composables/useShortcuts.ts` | 应用内快捷键（P0-16） |
| `src/composables/useTheme.ts` | 主题切换与持久化 |
| `src/composables/useContextMenu.ts` | 右键菜单（P0-17） |
| `src/composables/useDragDrop.ts` | 外部文件拖入 + 内部行拖拽 |
| `src/composables/useLyrics.ts` | 歌词解析、当前行计算、偏移、点击跳转 |
| `src/utils/format.ts` | 时长/文件大小/位率格式化 |
| `src/utils/color.ts` | 封面主色提取（Canvas）+ 占位色生成 |
| `src/utils/lrc.ts` | LRC 解析（行级，P2 扩展 A2 逐字） |
| `src/utils/debounce.ts` | 节流/防抖 |
| `src/components/layout/MainLayout.vue` | 三段式骨架：顶栏 + 左导航 + 内容区 + 播放条 + 右抽屉 |
| `src/components/layout/TopBar.vue` | 48px 顶栏：Logo、搜索框、主题、设置 |
| `src/components/layout/SideNav.vue` | 200px 左侧导航（可折叠到 64px） |
| `src/components/layout/PlayerBar.vue` | 72px 底部播放条 |
| `src/components/layout/RightDrawer.vue` | 320px 右侧抽屉（队列/歌词/详情 Tab） |
| `src/components/library/VirtualList.vue` | 通用虚拟滚动容器（行高固定 44px） |
| `src/components/library/TrackTable.vue` | 歌曲表格（列头排序、多选、键盘导航） |
| `src/components/library/TrackRow.vue` | 单行（封面缩略图 + 各列 + 收藏 + 更多） |
| `src/components/library/AlbumGrid.vue` | 专辑网格（180×180，间距 24） |
| `src/components/library/AlbumCard.vue` | 单个专辑卡片 |
| `src/components/library/ArtistList.vue` | 艺术家字母索引列表 |
| `src/components/library/ArtistCard.vue` | 艺术家条目（首字母色块） |
| `src/components/library/SortHeader.vue` | 可排序列头 |
| `src/components/player/PlayControls.vue` | 上一首/播放暂停/下一首 |
| `src/components/player/ProgressBar.vue` | 进度条（拖动、scrubbing 态） |
| `src/components/player/VolumeSlider.vue` | 音量滑块 + 静音 |
| `src/components/player/PlayModeButton.vue` | 播放模式切换 |
| `src/components/player/CoverArt.vue` | 封面（自定义协议 URL + 占位色块） |
| `src/components/player/LyricsPanel.vue` | 歌词面板（高亮滚动、点击跳转、偏移调整） |
| `src/components/player/QueuePanel.vue` | 播放队列（拖拽排序、点击跳转） |
| `src/components/player/NowPlaying.vue` | 正在播放大图模式内容 |
| `src/components/player/MiniPlayer.vue` | 迷你模式窗口内容 `[P1]` |
| `src/components/player/EqualizerPanel.vue` | 10 段均衡器面板 `[P1]` |
| `src/components/common/SearchBox.vue` | 搜索输入框（Ctrl+F 聚焦） |
| `src/components/common/ContextMenu.vue` | 通用右键菜单 |
| `src/components/common/Modal.vue` | 通用弹层 |
| `src/components/common/EmptyState.vue` | 空状态（无结果/无音乐源） |
| `src/components/common/ScanProgress.vue` | 扫描进度条 |
| `src/components/common/Toast.vue` | 轻提示 |
| `src/components/common/IconButton.vue` | 图标按钮 |
| `src/components/common/Skeleton.vue` | 骨架屏 |
| `src/components/common/TagEditor.vue` | 元数据编辑表单 `[P1]` |
| `src/components/settings/SettingsTabs.vue` | 设置页签容器 |
| `src/components/settings/GeneralSettings.vue` | 通用（开机自启、语言、关闭行为） |
| `src/components/settings/LibrarySettings.vue` | 音乐库（文件夹列表、扫描、类型过滤） |
| `src/components/settings/PlaybackSettings.vue` | 播放（设备、独占、归一化、模式） |
| `src/components/settings/EqualizerSettings.vue` | 均衡器设置 `[P1]` |
| `src/components/settings/ShortcutSettings.vue` | 快捷键列表与自定义 `[P1]` |
| `src/components/settings/AppearanceSettings.vue` | 外观（主题、字号、封面圆角） |
| `src/components/settings/AboutSettings.vue` | 关于（版本、许可） |
| `src/views/SongsView.vue` | 歌曲视图 |
| `src/views/AlbumsView.vue` | 专辑视图 |
| `src/views/AlbumDetailView.vue` | 专辑详情 |
| `src/views/ArtistsView.vue` | 艺术家视图 |
| `src/views/ArtistDetailView.vue` | 艺术家详情 |
| `src/views/FavoritesView.vue` | 我喜欢的音乐 |
| `src/views/PlaylistDetailView.vue` | 歌单详情 |
| `src/views/SearchView.vue` | 搜索结果 |
| `src/views/NowPlayingView.vue` | 正在播放（全屏/大图） |
| `src/views/SettingsView.vue` | 设置 |
| `src/views/MiniView.vue` | 迷你窗口入口 `[P1]` |

### 3.3 Rust 侧 `src-tauri/`

| 路径 | 职责 |
| --- | --- |
| `src-tauri/Cargo.toml` | 依赖声明、release profile |
| `src-tauri/Cargo.lock` | 锁文件（提交入库） |
| `src-tauri/build.rs` | `tauri_build::build()` |
| `src-tauri/tauri.conf.json` | 主配置：窗口、CSP、bundle、fileAssociations |
| `src-tauri/tauri.windows.conf.json` | Windows 平台覆盖（NSIS installMode、webviewInstallMode） |
| `src-tauri/capabilities/default.json` | 权限清单（最小化：只开 core + 用到的插件权限） |
| `src-tauri/icons/*` | 图标（32/128/256 png、icon.ico） |
| `src-tauri/windows/installer.nsh` | NSIS 钩子：注册右键菜单"用 XX 播放器打开"、文件夹右键项 |
| `src-tauri/src/main.rs` | 二进制入口，`#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` |
| `src-tauri/src/lib.rs` | `run()` 入口，组装 `app::build` |
| `src-tauri/src/app.rs` | Tauri Builder 组装：插件、状态、命令、协议、事件、窗口 |
| `src-tauri/src/error.rs` | `AppError` / `AppResult` 定义与序列化（前端可读错误码） |
| `src-tauri/src/state.rs` | `AppState` 结构与构造 |
| `src-tauri/src/config.rs` | 路径解析（数据目录、便携模式检测）、常量 |
| `src-tauri/src/logging.rs` | `tracing` 初始化（文件滚动日志，**不联网**） |
| `src-tauri/src/db/mod.rs` | `Db` 结构、open、PRAGMA 初始化 |
| `src-tauri/src/db/pool.rs` | 读连接池 + 单写线程 |
| `src-tauri/src/db/schema.rs` | DDL 常量（§4.1） |
| `src-tauri/src/db/migrations.rs` | `user_version` 驱动的迁移 |
| `src-tauri/src/db/track_repo.rs` | 曲目 CRUD、批量 upsert、收藏、标签更新 |
| `src-tauri/src/db/album_repo.rs` | 专辑查询与计数维护 |
| `src-tauri/src/db/artist_repo.rs` | 艺术家查询与计数维护 |
| `src-tauri/src/db/playlist_repo.rs` | 歌单 CRUD、曲目增删、排序、M3U 导入导出 |
| `src-tauri/src/db/history_repo.rs` | 播放历史与播放次数 |
| `src-tauri/src/db/search_repo.rs` | FTS5 查询、重建、增量同步 |
| `src-tauri/src/db/view_repo.rs` | 服务端视图：open/count/page（keyset 游标） |
| `src-tauri/src/db/settings_repo.rs` | KV 设置、播放状态持久化 |
| `src-tauri/src/library/mod.rs` | 模块导出 |
| `src-tauri/src/library/scanner.rs` | 扫描编排（全量/增量/指定路径）、进度、取消 |
| `src-tauri/src/library/walker.rs` | 目录遍历、扩展名过滤、排除规则 |
| `src-tauri/src/library/tagger.rs` | lofty 读取/写入封装 |
| `src-tauri/src/library/tag_normalizer.rs` | 乱码修复、sort key、拼音首字母 |
| `src-tauri/src/library/cover_store.rs` | 封面提取、缩放、磁盘缓存、LRU |
| `src-tauri/src/library/watcher.rs` | notify + debouncer，事件转扫描任务 |
| `src-tauri/src/library/dedupe.rs` | 重复检测 `[P1]` |
| `src-tauri/src/library/missing.rs` | 缺失文件标记与清理 `[P1]` |
| `src-tauri/src/library/lrc.rs` | LRC 加载与解析 |
| `src-tauri/src/library/pinyin.rs` | 拼音首字母常量表 |
| `src-tauri/src/audio/mod.rs` | 模块导出 |
| `src-tauri/src/audio/engine.rs` | `PlaybackEngine`：命令入口、状态机、解码线程、事件广播 |
| `src-tauri/src/audio/queue.rs` | 播放队列与四种播放模式 |
| `src-tauri/src/audio/decoder.rs` | `Decoder` trait + 工厂（按扩展名/探测选实现） |
| `src-tauri/src/audio/decoder_symphonia.rs` | symphonia 实现 |
| `src-tauri/src/audio/decoder_ape.rs` | ape-decoder 适配 `[P1]` |
| `src-tauri/src/audio/backend.rs` | `AudioBackend` / `OutputStream` trait |
| `src-tauri/src/audio/backend_cpal.rs` | cpal 实现（默认） |
| `src-tauri/src/audio/backend_wasapi.rs` | WASAPI 独占实现 `[P2]` |
| `src-tauri/src/audio/ring.rs` | 无锁 ring buffer（`rtrb` 封装） |
| `src-tauri/src/audio/position.rs` | `PositionEstimator`（墙钟锚点 + 延迟补偿） |
| `src-tauri/src/audio/dsp/mod.rs` | `DspChain` 组装 |
| `src-tauri/src/audio/dsp/biquad.rs` | RBJ biquad |
| `src-tauri/src/audio/dsp/equalizer.rs` | 10 段均衡器 |
| `src-tauri/src/audio/dsp/resampler.rs` | rubato 封装 |
| `src-tauri/src/audio/dsp/stretcher.rs` | `TimeStretcher` trait + wsola 实现 |
| `src-tauri/src/audio/dsp/loudness.rs` | 响度增益计算 + ebur128 测量 |
| `src-tauri/src/audio/dsp/limiter.rs` | 软限幅器 |
| `src-tauri/src/commands/mod.rs` | 命令注册汇总（`generate_handler!` 列表） |
| `src-tauri/src/commands/library_cmds.rs` | 库命令 |
| `src-tauri/src/commands/playback_cmds.rs` | 播放命令 |
| `src-tauri/src/commands/playlist_cmds.rs` | 歌单命令 |
| `src-tauri/src/commands/search_cmds.rs` | 搜索命令 |
| `src-tauri/src/commands/settings_cmds.rs` | 设置命令 |
| `src-tauri/src/commands/system_cmds.rs` | 系统命令（版本、打开文件位置、退出、窗口控制） |
| `src-tauri/src/desktop/mod.rs` | 模块导出 |
| `src-tauri/src/desktop/tray.rs` | 托盘图标与菜单 |
| `src-tauri/src/desktop/hotkeys.rs` | 全局热键注册与分发 `[P1]` |
| `src-tauri/src/desktop/cli.rs` | 命令行参数解析（文件关联打开、迷你模式） |
| `src-tauri/src/desktop/cover_protocol.rs` | `cover://` 协议处理器 |
| `src-tauri/src/desktop/window.rs` | 窗口创建、关闭行为、迷你窗口 |
| `src-tauri/src/dto/mod.rs` | DTO 导出 |
| `src-tauri/src/dto/track.rs` | `Track` / `TrackRow` / `TagPatch` |
| `src-tauri/src/dto/album.rs` | `Album` |
| `src-tauri/src/dto/artist.rs` | `Artist` |
| `src-tauri/src/dto/playlist.rs` | `Playlist` |
| `src-tauri/src/dto/playback.rs` | `PlaybackSnapshot` / `PlayMode` / `EqConfig` |
| `src-tauri/src/dto/scan.rs` | `ScanProgress` / `FsEvent` |
| `src-tauri/src/dto/search.rs` | `SearchResult` |
| `src-tauri/src/dto/settings.rs` | `AppSettings` / `PlayerState` |
| `src-tauri/src/dto/view.rs` | `ViewSpec` / `ViewId` / `Cursor` / `Page<T>` |

---

## 4. 数据模型

### 4.1 SQLite Schema（DDL）

> 文件：`src-tauri/src/db/schema.rs`。迁移由 `PRAGMA user_version` 驱动。**所有时间戳统一为 Unix 毫秒 INTEGER。**

```sql
-- ============ PRAGMA（连接建立时执行） ============
PRAGMA journal_mode   = WAL;
PRAGMA synchronous    = NORMAL;
PRAGMA foreign_keys   = ON;
PRAGMA busy_timeout   = 5000;
PRAGMA cache_size     = -64000;      -- 64 MB
PRAGMA temp_store     = MEMORY;
PRAGMA mmap_size      = 268435456;   -- 256 MB

-- ============ 音乐源 ============
CREATE TABLE IF NOT EXISTS source_folder (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    path          TEXT    NOT NULL UNIQUE,   -- 规范化绝对路径（小写盘符）
    added_at      INTEGER NOT NULL,
    last_scan_at  INTEGER,
    enabled       INTEGER NOT NULL DEFAULT 1
);

-- ============ 艺术家 ============
-- id = 1 为哨兵行「未知艺术家」，避免 NULL 参与唯一索引导致去重失效
CREATE TABLE IF NOT EXISTS artist (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    name          TEXT    NOT NULL UNIQUE,
    name_sort     TEXT    NOT NULL,
    name_pinyin   TEXT    NOT NULL DEFAULT '',
    cover_key     TEXT,
    track_count   INTEGER NOT NULL DEFAULT 0,
    album_count   INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO artist (id, name, name_sort, name_pinyin)
    VALUES (1, '未知艺术家', '未知艺术家', 'Z');

-- ============ 专辑 ============
CREATE TABLE IF NOT EXISTS album (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    title         TEXT    NOT NULL,
    title_sort    TEXT    NOT NULL,
    artist_id     INTEGER NOT NULL DEFAULT 1 REFERENCES artist(id) ON DELETE SET DEFAULT,
    year          INTEGER,
    genre         TEXT    NOT NULL DEFAULT '',
    cover_key     TEXT,
    cover_source  TEXT,                        -- embedded | folder | generated
    track_count   INTEGER NOT NULL DEFAULT 0,
    duration_ms   INTEGER NOT NULL DEFAULT 0,
    UNIQUE (title, artist_id, year)
);

-- ============ 曲目 ============
CREATE TABLE IF NOT EXISTS track (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id       INTEGER REFERENCES source_folder(id) ON DELETE CASCADE,
    path            TEXT    NOT NULL UNIQUE,
    path_hash       BLOB    NOT NULL,          -- blake3(path) 前 16 字节
    file_size       INTEGER NOT NULL,
    mtime           INTEGER NOT NULL,
    ctime           INTEGER NOT NULL,
    format          TEXT    NOT NULL,          -- mp3|flac|wav|ogg|m4a|ape
    codec           TEXT    NOT NULL DEFAULT '',
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    bitrate         INTEGER,
    sample_rate     INTEGER,
    channels        INTEGER,
    bits_per_sample INTEGER,
    title           TEXT    NOT NULL DEFAULT '',
    title_sort      TEXT    NOT NULL DEFAULT '',
    artist_id       INTEGER NOT NULL DEFAULT 1 REFERENCES artist(id) ON DELETE SET DEFAULT,
    album_id        INTEGER NOT NULL DEFAULT 1 REFERENCES album(id)  ON DELETE SET DEFAULT,
    genre           TEXT    NOT NULL DEFAULT '',
    year            INTEGER,
    track_no        INTEGER,
    disc_no         INTEGER,
    composer        TEXT    NOT NULL DEFAULT '',
    comment         TEXT    NOT NULL DEFAULT '',
    lyrics_embedded TEXT,
    lrc_path        TEXT,
    cover_key       TEXT,
    cover_source    TEXT,
    loudness_lufs   REAL,
    file_hash       BLOB,                      -- 部分哈希，用于重复检测 [P1]
    play_count      INTEGER NOT NULL DEFAULT 0,
    last_played_at  INTEGER,
    favorite        INTEGER NOT NULL DEFAULT 0,
    rating          INTEGER NOT NULL DEFAULT 0,
    status          INTEGER NOT NULL DEFAULT 0, -- 0=ok 1=missing 2=unreadable
    tag_encoding    TEXT    NOT NULL DEFAULT 'utf8',
    added_at        INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

-- ============ 歌单 ============
CREATE TABLE IF NOT EXISTS playlist (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    name          TEXT    NOT NULL,
    description   TEXT    NOT NULL DEFAULT '',
    cover_key     TEXT,
    sort_order    INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS playlist_track (
    playlist_id   INTEGER NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
    track_id      INTEGER NOT NULL REFERENCES track(id)    ON DELETE CASCADE,
    position      INTEGER NOT NULL,
    added_at      INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
) WITHOUT ROWID;

-- ============ 播放历史 ============
CREATE TABLE IF NOT EXISTS play_history (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id      INTEGER NOT NULL REFERENCES track(id) ON DELETE CASCADE,
    played_at     INTEGER NOT NULL,
    played_ms     INTEGER NOT NULL DEFAULT 0
);

-- ============ 播放队列（持久化） ============
CREATE TABLE IF NOT EXISTS queue_item (
    position      INTEGER PRIMARY KEY,
    track_id      INTEGER NOT NULL REFERENCES track(id) ON DELETE CASCADE
);

-- ============ 播放器状态（单行） ============
CREATE TABLE IF NOT EXISTS player_state (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    current_track_id INTEGER REFERENCES track(id) ON DELETE SET NULL,
    position_ms     INTEGER NOT NULL DEFAULT 0,
    play_mode       TEXT    NOT NULL DEFAULT 'sequence',
    volume          REAL    NOT NULL DEFAULT 0.8,
    muted           INTEGER NOT NULL DEFAULT 0,
    tempo           REAL    NOT NULL DEFAULT 1.0,
    normalize       INTEGER NOT NULL DEFAULT 0,
    eq_enabled      INTEGER NOT NULL DEFAULT 0,
    eq_preset       TEXT    NOT NULL DEFAULT 'flat',
    eq_bands        TEXT    NOT NULL DEFAULT '[0,0,0,0,0,0,0,0,0,0]',
    shuffle_seed    INTEGER NOT NULL DEFAULT 0,
    updated_at      INTEGER NOT NULL
);

-- ============ 设置 KV ============
CREATE TABLE IF NOT EXISTS setting (
    key           TEXT    PRIMARY KEY,
    value         TEXT    NOT NULL,           -- JSON
    updated_at    INTEGER NOT NULL
) WITHOUT ROWID;

-- ============ 全文索引 ============
CREATE VIRTUAL TABLE IF NOT EXISTS track_fts USING fts5(
    track_id UNINDEXED,
    title,
    artist,
    album,
    file_name,
    tokenize = 'trigram'
);

-- ============ 索引 ============
CREATE INDEX IF NOT EXISTS idx_track_artist      ON track(artist_id, title_sort, id);
CREATE INDEX IF NOT EXISTS idx_track_album       ON track(album_id, disc_no, track_no, id);
CREATE INDEX IF NOT EXISTS idx_track_title_sort  ON track(title_sort, id);
CREATE INDEX IF NOT EXISTS idx_track_added       ON track(added_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_track_last_played ON track(last_played_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_track_play_count  ON track(play_count DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_track_source      ON track(source_id);
CREATE INDEX IF NOT EXISTS idx_track_path_hash   ON track(path_hash);
CREATE INDEX IF NOT EXISTS idx_track_status      ON track(status) WHERE status <> 0;
CREATE INDEX IF NOT EXISTS idx_track_favorite    ON track(favorite, title_sort, id) WHERE favorite = 1;
CREATE INDEX IF NOT EXISTS idx_track_loudness    ON track(loudness_lufs) WHERE loudness_lufs IS NULL;
CREATE INDEX IF NOT EXISTS idx_track_file_hash   ON track(file_hash) WHERE file_hash IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_album_title_sort  ON album(title_sort, id);
CREATE INDEX IF NOT EXISTS idx_album_artist      ON album(artist_id, year, id);
CREATE INDEX IF NOT EXISTS idx_album_year        ON album(year, id);

CREATE INDEX IF NOT EXISTS idx_artist_name_sort  ON artist(name_sort, id);
CREATE INDEX IF NOT EXISTS idx_artist_pinyin     ON artist(name_pinyin, id);

CREATE INDEX IF NOT EXISTS idx_pt_order          ON playlist_track(playlist_id, position);
CREATE INDEX IF NOT EXISTS idx_pt_track          ON playlist_track(track_id);

CREATE INDEX IF NOT EXISTS idx_history_time      ON play_history(played_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_history_track     ON play_history(track_id);
```

**说明：**
- `track_fts` 由 `SearchRepo::upsert_fts` 在写事务中**显式同步**（不用触发器，避免跨表 join 触发器的性能坑）；提供 `rebuild_fts()` 全量重建入口（设置页"重建索引"按钮 + 迁移时调用）。
- **不建 FTS 触发器**的理由：批量写入时触发器会逐行执行 SQL，10 万行明显变慢；显式批量同步更快且可控。
- `queue_item` / `player_state` 用于 P0-14"重启后完整恢复"。

### 4.2 关键查询（索引覆盖验证）

```sql
-- 歌曲视图（keyset 游标，按标题排序）
SELECT t.id, t.title, t.title_sort, t.artist_id, a.name, t.album_id, al.title,
       t.duration_ms, t.cover_key, t.favorite, t.format, t.track_no, t.disc_no
FROM track t
JOIN artist a  ON a.id  = t.artist_id
JOIN album  al ON al.id = t.album_id
WHERE (t.title_sort, t.id) > (?1, ?2)
  AND t.status = 0
ORDER BY t.title_sort, t.id
LIMIT 200;

-- 视图总数（走索引，不扫表）
SELECT COUNT(*) FROM track WHERE status = 0;

-- 搜索（trigram）
SELECT t.id, t.title, a.name, al.title, t.duration_ms, t.cover_key
FROM track_fts f
JOIN track t  ON t.id = f.track_id
JOIN artist a ON a.id = t.artist_id
JOIN album al ON al.id = t.album_id
WHERE track_fts MATCH ?1 AND t.status = 0
ORDER BY rank
LIMIT 50;
```

### 4.3 Rust 核心结构体定义

> 完整类图见 `docs/class-diagram.mermaid`。以下为字段与类型签名（不含实现）。

```rust
// ===== src-tauri/src/config.rs =====
pub struct AppPaths {
    pub data_dir:  PathBuf,   // %APPDATA%\LocalMusicPlayer 或便携模式 <exe_dir>\data
    pub db_file:   PathBuf,   // data_dir/library.db
    pub cover_dir: PathBuf,   // data_dir/covers
    pub log_dir:   PathBuf,   // data_dir/logs
    pub exe_dir:   PathBuf,
    pub portable:  bool,      // exe 同目录存在 portable.flag 时为 true
}

// ===== src-tauri/src/error.rs =====
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("数据库错误: {0}")]        Db(#[from] rusqlite::Error),
    #[error("IO 错误: {0}")]           Io(#[from] std::io::Error),
    #[error("标签解析失败: {0}")]      Tag(String),
    #[error("解码失败: {0}")]          Decode(String),
    #[error("音频设备错误: {0}")]      AudioDevice(String),
    #[error("文件不存在: {0}")]        FileNotFound(String),
    #[error("参数非法: {0}")]          InvalidArgument(String),
    #[error("扫描进行中")]             ScanInProgress,
    #[error("未找到: {0}")]            NotFound(String),
    #[error("内部错误: {0}")]          Internal(String),
}
pub type AppResult<T> = Result<T, AppError>;
// 序列化为 { code: String, message: String }，code 为稳定的机器可读标识

// ===== src-tauri/src/dto/track.rs =====
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub title_sort: String,
    pub artist_id: i64,
    pub artist_name: String,
    pub album_id: i64,
    pub album_title: String,
    pub genre: String,
    pub year: Option<i32>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub duration_ms: u64,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub format: String,
    pub cover_key: Option<String>,
    pub favorite: bool,
    pub play_count: u32,
    pub status: u8,
}

#[derive(Debug, Clone)]
pub struct TrackRow {           // 扫描产出，写库用
    pub source_id: Option<i64>,
    pub path: PathBuf,
    pub path_hash: [u8; 16],
    pub file_size: u64,
    pub mtime: i64,
    pub ctime: i64,
    pub format: String,
    pub codec: String,
    pub duration_ms: u64,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bits_per_sample: Option<u16>,
    pub title: String,
    pub title_sort: String,
    pub artist_name: String,
    pub album_title: String,
    pub album_artist_name: String,
    pub genre: String,
    pub year: Option<i32>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub composer: String,
    pub comment: String,
    pub lyrics_embedded: Option<String>,
    pub lrc_path: Option<PathBuf>,
    pub cover_key: Option<String>,
    pub cover_source: Option<String>,
    pub loudness_lufs: Option<f32>,
    pub tag_encoding: String,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TagPatch {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub composer: Option<String>,
    pub comment: Option<String>,
    pub lyrics: Option<String>,
    pub write_to_file: bool,     // false = 仅改库；true = 同时写回文件标签
}

// ===== src-tauri/src/dto/album.rs / artist.rs / playlist.rs =====
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub id: i64, pub title: String, pub title_sort: String,
    pub artist_id: i64, pub artist_name: String,
    pub year: Option<i32>, pub genre: String,
    pub cover_key: Option<String>,
    pub track_count: u32, pub duration_ms: u64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Artist {
    pub id: i64, pub name: String, pub name_sort: String, pub name_pinyin: String,
    pub cover_key: Option<String>,
    pub track_count: u32, pub album_count: u32,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: i64, pub name: String, pub description: String,
    pub cover_key: Option<String>,
    pub track_count: u32, pub duration_ms: u64, pub sort_order: u32,
}

// ===== src-tauri/src/dto/view.rs =====
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ViewSpec {
    pub kind: ViewKind,              // songs|albums|artists|albumDetail|artistDetail|playlistDetail|favorites|history
    pub owner_id: Option<i64>,
    pub sort: SortKey,               // title|artist|album|duration|addedAt|playCount|year|trackNo
    pub desc: bool,
    pub only_missing: bool,
}

pub type ViewId = u64;               // 服务端分配的视图句柄（带 TTL，闲置 10 分钟回收）

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Cursor { pub sort_key: String, pub id: i64 }

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> { pub total: u64, pub next_cursor: Option<Cursor>, pub rows: Vec<T> }

// ===== src-tauri/src/dto/playback.rs =====
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PlayMode { Sequence, LoopAll, LoopOne, Shuffle }

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSnapshot {
    pub track_id: Option<i64>,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub playing: bool,
    pub volume: f32,
    pub muted: bool,
    pub mode: PlayMode,
    pub queue_len: u32,
    pub queue_cursor: u32,
    pub tempo: f32,
    pub eq_enabled: bool,
    pub normalize: bool,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct EqConfig { pub enabled: bool, pub preset: String, pub bands: [f32; 10] }

// ===== src-tauri/src/dto/scan.rs =====
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub scan_id: u64,
    pub phase: u8,              // 0 idle 1 walk 2 index 3 parse 4 write 5 cover 6 done
    pub discovered: u64,
    pub processed: u64,
    pub added: u64,
    pub updated: u64,
    pub removed: u64,
    pub failed: u64,
    pub elapsed_ms: u64,
    pub current_path: String,
}

// ===== src-tauri/src/dto/search.rs =====
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub tracks: Vec<Track>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
    pub total_tracks: u64,
    pub elapsed_ms: u64,
}

// ===== src-tauri/src/library/scanner.rs =====
pub struct Scanner {
    pub state:  Arc<AtomicU8>,
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<Mutex<ScanProgress>>,
    pub db:     Arc<Db>,
    pub covers: Arc<CoverStore>,
    pub emitter: Arc<dyn Fn(ScanEvent) + Send + Sync>,
}
impl Scanner {
    pub fn new(db: Arc<Db>, covers: Arc<CoverStore>, emitter: Arc<dyn Fn(ScanEvent) + Send + Sync>) -> Arc<Self>;
    pub fn start_full(&self, folders: Vec<PathBuf>) -> AppResult<u64>;
    pub fn start_incremental(&self, folders: Vec<PathBuf>) -> AppResult<u64>;
    pub fn start_paths(&self, paths: Vec<PathBuf>) -> AppResult<u64>;
    pub fn cancel(&self);
    pub fn progress(&self) -> ScanProgress;
    pub fn is_running(&self) -> bool;
}

// ===== src-tauri/src/library/tag_normalizer.rs =====
pub struct TagNormalizer;
impl TagNormalizer {
    pub fn fix_mojibake(s: &str) -> (String, &'static str);   // (修复后, 编码标识)
    pub fn try_decode(bytes: &[u8], enc: &'static Encoding) -> Option<String>;
    pub fn sort_key(s: &str) -> String;
    pub fn pinyin_initials(s: &str) -> String;
    pub fn strip_leading_article(s: &str) -> &str;
}

// ===== src-tauri/src/library/cover_store.rs =====
pub struct CoverStore { /* moka::sync::Cache<String, Bytes> + cover_dir */ }
impl CoverStore {
    pub fn new(dir: PathBuf, mem_cap_bytes: u64) -> AppResult<Arc<Self>>;
    pub fn extract_for_track(&self, path: &Path) -> AppResult<Option<String>>;
    pub fn extract_for_album(&self, album_id: i64) -> AppResult<Option<String>>;
    pub fn thumb(&self, key: &str, size: u32) -> AppResult<Bytes>;   // size ∈ {180, 320, 640}
    pub fn evict(&self, key: &str) -> AppResult<()>;
    pub fn purge_orphans(&self, keep_days: u32) -> AppResult<u64>;
}

// ===== src-tauri/src/audio/decoder.rs =====
pub struct AudioProps {
    pub sample_rate: u32, pub channels: u16,
    pub duration: Option<Duration>, pub codec: String,
}
pub struct AudioBuffer { pub sample_rate: u32, pub channels: u16, pub samples: Vec<f32> /* interleaved */ }
pub enum SeekMode { Accurate, Coarse }

pub trait Decoder: Send {
    fn props(&self) -> &AudioProps;
    fn next_buffer(&mut self) -> AppResult<Option<AudioBuffer>>;
    fn seek(&mut self, pos: Duration, mode: SeekMode) -> AppResult<Duration>;
}
pub fn open_decoder(path: &Path) -> AppResult<Box<dyn Decoder>>;

// ===== src-tauri/src/audio/backend.rs =====
pub struct DeviceInfo { pub id: String, pub name: String, pub is_default: bool }
pub struct OutputConfig { pub device_id: Option<String>, pub sample_rate: u32, pub channels: u16, pub exclusive: bool }

pub trait OutputStream: Send {
    fn play(&self) -> AppResult<()>;
    fn pause(&self) -> AppResult<()>;
    fn sample_rate(&self) -> u32;
    fn channels(&self) -> u16;
}
pub trait AudioBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn list_devices(&self) -> AppResult<Vec<DeviceInfo>>;
    fn open(&self, cfg: OutputConfig, sink: Box<dyn FnMut(&mut [f32]) + Send>) -> AppResult<Box<dyn OutputStream>>;
}

// ===== src-tauri/src/audio/dsp/* =====
pub struct Biquad { pub b0: f64, pub b1: f64, pub b2: f64, pub a1: f64, pub a2: f64, z1: [f64; 2], z2: [f64; 2] }
impl Biquad {
    pub fn peaking(freq: f32, q: f32, gain_db: f32, sample_rate: u32) -> Self;
    pub fn tick(&mut self, x: f64, ch: usize) -> f64;
    pub fn reset(&mut self);
}
pub const EQ_FREQS: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

pub struct Equalizer { bands: [Biquad; 10], enabled: bool, targets: [f32; 10], current: [f32; 10] }
impl Equalizer {
    pub fn new(sample_rate: u32) -> Self;
    pub fn set_gains(&mut self, gains_db: [f32; 10]);
    pub fn set_enabled(&mut self, on: bool);
    pub fn process(&mut self, buf: &mut [f32], channels: u16);
    pub fn reset(&mut self);
}

pub trait TimeStretcher: Send {
    fn set_tempo(&mut self, tempo: f32);
    fn push(&mut self, frames: &[f32]);
    fn pull(&mut self, out: &mut [f32]) -> usize;
    fn flush(&mut self, out: &mut [f32]) -> usize;
    fn reset(&mut self);
}

pub struct LoudnessGain { pub enabled: bool, pub target_lufs: f32, pub gain_db: f32 }
impl LoudnessGain { pub fn set_track(&mut self, track_lufs: Option<f32>); pub fn linear_gain(&self) -> f32; }

pub struct Limiter { pub threshold: f32, pub release_coeff: f32, env: f32 }
impl Limiter { pub fn tick(&mut self, x: f32) -> f32; }

pub struct DspChain { pub eq: Equalizer, pub resampler: Option<Resampler>, pub stretcher: Option<Box<dyn TimeStretcher>>, pub gain: LoudnessGain, pub limiter: Limiter, fade: f32, fade_target: f32 }
impl DspChain {
    pub fn new(cfg: DspConfig) -> Self;
    pub fn reconfigure(&mut self, cfg: DspConfig);
    pub fn process(&mut self, input: &[f32], output: &mut [f32], channels: u16);
    pub fn reset_state(&mut self);
    pub fn fade_to(&mut self, target: f32, ms: u32);
}

// ===== src-tauri/src/audio/queue.rs =====
pub struct Queue { pub items: Vec<i64>, pub cursor: usize, pub mode: PlayMode, pub shuffle_order: Vec<usize>, pub seed: u64 }
impl Queue {
    pub fn set(&mut self, ids: Vec<i64>, start: usize);
    pub fn insert_next(&mut self, ids: Vec<i64>);
    pub fn append(&mut self, ids: Vec<i64>);
    pub fn remove(&mut self, pos: usize);
    pub fn move_item(&mut self, from: usize, to: usize);
    pub fn clear(&mut self);
    pub fn next_index(&mut self) -> Option<usize>;
    pub fn prev_index(&mut self) -> Option<usize>;
    pub fn reshuffle(&mut self);
}

// ===== src-tauri/src/audio/engine.rs =====
pub struct PlaybackEngine { /* 内部字段见类图 */ }
impl PlaybackEngine {
    pub fn new(ctx: EngineCtx) -> AppResult<Arc<Self>>;
    pub fn play_track(&self, track_id: i64) -> AppResult<()>;
    pub fn play_at(&self, position_ms: u64) -> AppResult<()>;
    pub fn pause(&self) -> AppResult<()>;
    pub fn resume(&self) -> AppResult<()>;
    pub fn stop(&self) -> AppResult<()>;
    pub fn seek(&self, position_ms: u64) -> AppResult<()>;
    pub fn next(&self) -> AppResult<()>;
    pub fn prev(&self) -> AppResult<()>;
    pub fn set_volume(&self, v: f32) -> AppResult<()>;
    pub fn set_muted(&self, m: bool) -> AppResult<()>;
    pub fn set_play_mode(&self, m: PlayMode) -> AppResult<()>;
    pub fn set_queue(&self, ids: Vec<i64>, start: usize) -> AppResult<()>;
    pub fn enqueue_next(&self, ids: Vec<i64>) -> AppResult<()>;
    pub fn append_queue(&self, ids: Vec<i64>) -> AppResult<()>;
    pub fn remove_from_queue(&self, pos: usize) -> AppResult<()>;
    pub fn move_queue_item(&self, from: usize, to: usize) -> AppResult<()>;
    pub fn clear_queue(&self) -> AppResult<()>;
    pub fn set_eq(&self, cfg: EqConfig) -> AppResult<()>;
    pub fn set_tempo(&self, t: f32) -> AppResult<()>;
    pub fn set_normalize(&self, on: bool) -> AppResult<()>;
    pub fn set_output_device(&self, device_id: Option<String>) -> AppResult<()>;
    pub fn snapshot(&self) -> PlaybackSnapshot;
    pub fn subscribe(&self, cb: Box<dyn Fn(PlaybackEvent) + Send + Sync>);
}

// ===== src-tauri/src/state.rs =====
pub struct AppState {
    pub paths:    Arc<AppPaths>,
    pub db:       Arc<Db>,
    pub engine:   Arc<PlaybackEngine>,
    pub scanner:  Arc<Scanner>,
    pub watcher:  Arc<Watcher>,
    pub covers:   Arc<CoverStore>,
    pub hotkeys:  Arc<HotkeyManager>,
    pub settings: Arc<SettingsStore>,
    pub handle:   AppHandle,
}
```

---

## 5. 核心接口定义

### 5.1 播放引擎 API（Rust 内部）

见 §4.3 `PlaybackEngine`。补充事件定义：

```rust
// src-tauri/src/audio/engine.rs
pub enum PlaybackEvent {
    State(PlaybackSnapshot),            // 状态变化（切歌/播放/暂停/模式/音量）
    Position { position_ms: u64 },      // 250ms 一次，仅播放中
    TrackEnded { track_id: i64 },
    Error { code: String, message: String },
    DeviceChanged { device_id: Option<String> },
}
```

**引擎状态机：**
```
Idle ──play_track──► Loading ──解码就绪──► Playing ──pause──► Paused
  ▲                     │                      │                 │
  │                     └──解码失败──► Error    ├──next/prev──► Loading
  │                                            └──播完──► Loading（下一首）
  └──────────────────stop / 队列清空───────────────────────────┘
Seeking（叠加态）：任意状态 + seek → 淡出 → 换源 → 淡入 → 回到原状态
```

**generation 机制：** 每次 `play_track`/`seek`/`next`/`prev` 自增 `AtomicU64 generation`。解码线程每次产出 buffer 前检查 generation，不匹配则立即丢弃并退出 —— 这是防止"快速切歌时旧音频串进新歌"的关键。

### 5.2 库管理 API（Rust 内部）

```rust
// ViewRepo — 服务端视图
pub fn open_view(&self, spec: ViewSpec) -> AppResult<ViewId>;
pub fn close_view(&self, id: ViewId) -> AppResult<()>;
pub fn view_count(&self, id: ViewId) -> AppResult<u64>;
pub fn view_page(&self, id: ViewId, cursor: Option<Cursor>, limit: u32) -> AppResult<Page<Track>>;
pub fn view_page_albums(&self, id: ViewId, cursor: Option<Cursor>, limit: u32) -> AppResult<Page<Album>>;
pub fn view_page_artists(&self, id: ViewId, cursor: Option<Cursor>, limit: u32) -> AppResult<Page<Artist>>;

// TrackRepo
pub fn upsert_batch(&self, tx: &mut WriteTx, rows: &[TrackRow]) -> AppResult<Vec<i64>>;
pub fn delete_missing(&self, tx: &mut WriteTx, ids: &[i64]) -> AppResult<()>;
pub fn get_by_id(&self, id: i64) -> AppResult<Option<Track>>;
pub fn get_many(&self, ids: &[i64]) -> AppResult<Vec<Track>>;
pub fn find_by_path(&self, path: &Path) -> AppResult<Option<Track>>;
pub fn set_favorite(&self, id: i64, fav: bool) -> AppResult<()>;
pub fn update_tags(&self, id: i64, patch: &TagPatch) -> AppResult<Track>;
pub fn mark_missing(&self) -> AppResult<u32>;
pub fn purge_missing(&self) -> AppResult<u32>;

// SearchRepo
pub fn search(&self, query: &str, limit: u32) -> AppResult<SearchResult>;
pub fn rebuild_fts(&self) -> AppResult<()>;
pub fn upsert_fts(&self, tx: &mut WriteTx, track_ids: &[i64]) -> AppResult<()>;

// PlaylistRepo
pub fn list(&self) -> AppResult<Vec<Playlist>>;
pub fn create(&self, name: &str, desc: &str) -> AppResult<Playlist>;
pub fn rename(&self, id: i64, name: &str) -> AppResult<()>;
pub fn delete(&self, id: i64) -> AppResult<()>;
pub fn add_tracks(&self, id: i64, track_ids: &[i64]) -> AppResult<u32>;
pub fn remove_track(&self, id: i64, track_id: i64) -> AppResult<()>;
pub fn reorder(&self, id: i64, track_id: i64, new_pos: u32) -> AppResult<()>;
pub fn export_m3u(&self, id: i64, path: &Path) -> AppResult<()>;
pub fn import_m3u(&self, path: &Path, name: Option<&str>) -> AppResult<Playlist>;

// SettingsStore
pub fn get(&self, key: &str) -> AppResult<Option<serde_json::Value>>;
pub fn set(&self, key: &str, value: serde_json::Value) -> AppResult<()>;
pub fn get_all(&self) -> AppResult<serde_json::Map<String, serde_json::Value>>;
pub fn player_state(&self) -> AppResult<PlayerState>;
pub fn save_player_state(&self, s: &PlayerState) -> AppResult<()>;
```

### 5.3 前端可调用命令清单（Tauri Commands）

> 全部返回 `AppResult<T>`，错误序列化为 `{ code, message }`。
> 标注 `async` 的命令在 tokio 线程池执行，不阻塞 UI。

#### 库管理（`library_cmds.rs`）

| 命令 | 签名 | 说明 |
| --- | --- | --- |
| `get_app_info` | `() -> AppInfo` | 版本、数据目录、便携模式、DB 大小 |
| `list_source_folders` | `() -> Vec<SourceFolder>` | 音乐源列表 |
| `add_source_folders` | `(paths: Vec<String>) -> AddFoldersResult` | 添加并触发扫描（async） |
| `remove_source_folder` | `(id: i64, removeTracks: bool) -> ()` | 移除（可选同时删曲目） |
| `start_scan` | `(mode: "full" \| "incremental") -> u64` | 返回 scanId |
| `cancel_scan` | `() -> ()` | |
| `get_scan_progress` | `() -> ScanProgress` | 供页面刷新时补拉 |
| `open_view` | `(spec: ViewSpec) -> u64` | 返回 viewId |
| `close_view` | `(viewId: u64) -> ()` | |
| `view_count` | `(viewId: u64) -> u64` | |
| `query_view` | `(viewId: u64, cursor: Option<Cursor>, limit: u32) -> Page<Track>` | 歌曲分页 |
| `query_view_albums` | `(viewId: u64, cursor: Option<Cursor>, limit: u32) -> Page<Album>` | |
| `query_view_artists` | `(viewId: u64, cursor: Option<Cursor>, limit: u32) -> Page<Artist>` | |
| `get_tracks` | `(ids: Vec<i64>) -> Vec<Track>` | 按 id 批量取（队列/收藏） |
| `get_album` | `(id: i64) -> AlbumDetail` | 含曲目列表（分页走 view） |
| `get_artist` | `(id: i64) -> ArtistDetail` | |
| `set_favorite` | `(trackId: i64, favorite: bool) -> ()` | |
| `set_rating` | `(trackId: i64, rating: u8) -> ()` | `[P2]` |
| `update_track_tags` | `(trackId: i64, patch: TagPatch) -> Track` | `[P1]` |
| `batch_update_tags` | `(trackIds: Vec<i64>, patch: TagPatch) -> u32` | `[P1]` |
| `rebuild_search_index` | `() -> ()` | 异步 |
| `find_duplicates` | `() -> Vec<DuplicateGroup>` | `[P1]` |
| `mark_missing_files` | `() -> u32` | `[P1]` |
| `purge_missing_files` | `() -> u32` | `[P1]` |
| `get_lyrics` | `(trackId: i64) -> Option<LyricsPayload>` | 含 source（lrc/embedded/manual）与 offset |
| `save_manual_lyrics` | `(trackId: i64, text: String, offsetMs: i64) -> ()` | |
| `reveal_in_explorer` | `(path: String) -> ()` | 走 opener 插件 |

#### 播放（`playback_cmds.rs`）

| 命令 | 签名 |
| --- | --- |
| `play_track` | `(trackId: i64, queueIds: Option<Vec<i64>>, startIndex: Option<u32>) -> ()` |
| `play_pause` | `() -> ()` |
| `pause` / `resume` / `stop` | `() -> ()` |
| `playback_seek` | `(positionMs: u64) -> ()` |
| `playback_next` / `playback_prev` | `() -> ()` |
| `set_volume` | `(volume: f32) -> ()` |
| `set_muted` | `(muted: bool) -> ()` |
| `set_play_mode` | `(mode: String) -> ()` |
| `get_playback_snapshot` | `() -> PlaybackSnapshot` |
| `set_queue` | `(trackIds: Vec<i64>, startIndex: u32) -> ()` |
| `enqueue_next` | `(trackIds: Vec<i64>) -> ()` |
| `append_queue` | `(trackIds: Vec<i64>) -> ()` |
| `remove_from_queue` | `(position: u32) -> ()` |
| `move_queue_item` | `(from: u32, to: u32) -> ()` |
| `clear_queue` | `() -> ()` |
| `get_queue` | `() -> QueuePayload`（含 trackIds + 完整 Track 列表，分页 limit 500） |
| `set_equalizer` | `(config: EqConfig) -> ()` `[P1]` |
| `set_tempo` | `(tempo: f32) -> ()` `[P1]` |
| `set_normalize` | `(enabled: bool) -> ()` `[P1]` |
| `list_audio_devices` | `() -> Vec<DeviceInfo>` |
| `set_audio_device` | `(deviceId: Option<String>) -> ()` |
| `get_play_history` | `(limit: u32) -> Vec<Track>` `[P1]` |
| `clear_play_history` | `() -> ()` `[P1]` |

#### 歌单（`playlist_cmds.rs`）

| 命令 | 签名 |
| --- | --- |
| `list_playlists` | `() -> Vec<Playlist>` |
| `create_playlist` | `(name: String, description: String) -> Playlist` |
| `rename_playlist` | `(id: i64, name: String, description: String) -> ()` |
| `delete_playlist` | `(id: i64) -> ()` |
| `add_tracks_to_playlist` | `(id: i64, trackIds: Vec<i64>) -> u32` |
| `remove_track_from_playlist` | `(id: i64, trackId: i64) -> ()` |
| `reorder_playlist_track` | `(id: i64, trackId: i64, newPosition: u32) -> ()` |
| `export_playlist_m3u` | `(id: i64, path: String) -> ()` `[P1]` |
| `import_playlist_m3u` | `(path: String, name: Option<String>) -> Playlist` `[P1]` |

#### 搜索（`search_cmds.rs`）

| 命令 | 签名 |
| --- | --- |
| `search` | `(query: String, limit: u32, seq: u64) -> SearchResult` |

#### 设置（`settings_cmds.rs`）

| 命令 | 签名 |
| --- | --- |
| `get_settings` | `() -> Map<String, Value>` |
| `set_setting` | `(key: String, value: Value) -> ()` |
| `set_theme` | `(theme: "dark" \| "light" \| "system") -> ()` |
| `get_shortcuts` | `() -> Vec<ShortcutBinding>` |
| `set_shortcut` | `(action: String, accelerator: Option<String>) -> ()` `[P1]` |
| `set_autostart` | `(enabled: bool) -> ()` |
| `set_close_behavior` | `(behavior: "tray" \| "quit" \| "ask") -> ()` |

#### 系统（`system_cmds.rs`）

| 命令 | 签名 |
| --- | --- |
| `get_version` | `() -> String` |
| `open_path_externally` | `(path: String) -> ()` |
| `import_dropped_paths` | `(paths: Vec<String>, playlistId: Option<i64>) -> ImportResult` |
| `take_launch_files` | `() -> Vec<String>`（文件关联/命令行传入的路径，前端启动时取一次） |
| `set_mini_mode` | `(enabled: bool) -> ()` `[P1]` |
| `set_fullscreen` | `(enabled: bool) -> ()` |
| `quit_app` | `() -> ()` |
| `check_webview2` | `() -> WebView2Status`（诊断用，不联网） |

### 5.4 事件清单（Rust → 前端）

| 事件名 | Payload | 触发时机 | 频率 |
| --- | --- | --- | --- |
| `playback://state` | `PlaybackSnapshot` | 切歌/播放/暂停/模式/音量/均衡器变更 | 事件驱动 |
| `playback://position` | `{ positionMs }` | 播放中 | **250ms 一次**（仅播放时） |
| `playback://ended` | `{ trackId }` | 曲目播完 | 事件驱动 |
| `playback://error` | `{ code, message }` | 解码/设备错误 | 事件驱动 |
| `scan://progress` | `ScanProgress` | 扫描中（**走 Channel，不用 Event**） | 100ms 节流 |
| `scan://finished` | `ScanProgress` | 扫描结束 | 一次 |
| `library://changed` | `{ added: [i64], updated: [i64], removed: [i64] }` | 库变更 | 事件驱动 |
| `settings://changed` | `{ key, value }` | 设置变更 | 事件驱动 |
| `window://close-requested` | `{}` | 用户点关闭按钮 | 事件驱动 |
| `tray://action` | `{ action }` | 托盘菜单点击 | 事件驱动 |

---

## 6. 关键流程时序图

> 独立文件：`docs/sequence-diagram.mermaid`（含全部 5 张）。以下为摘要。

### 6.1 首次扫描入库
见 `sequence-diagram.mermaid` ①。要点：
- 遍历与解析**流水线化**：walkdir 产出 `FileEntry` 的同时，rayon 已在解析已发现的文件（不等遍历结束）；
- 解析结果按 500 行一批提交事务，避免长事务阻塞读；
- 封面提取在扫描"完成"之后**继续后台运行**，不计入 3 分钟预算。

### 6.2 双击播放一首歌
见 ②。要点：
- **输出流常驻**，切歌零设备开销；
- 解码线程预读 4 个 packet（约 100ms 音频）后才 `stream.play()`；
- `generation` 自增作废在途解码；
- `PositionEstimator` 用墙钟锚点 + 设备延迟补偿，避免每帧回调。

### 6.3 拖动进度条
见 ③。要点：
- 前端 scrubbing 态期间**停止消费** `playback://position`，只发一次 seek（松手）；
- 引擎侧 10ms 淡出 → seek + 预读 → 重置 DSP 状态 → 10ms 淡入；
- **流不重建**是 200ms 达标的关键。

### 6.4 搜索
见 ④。要点：
- 前端 120ms debounce + `seq` 序号取消过期响应；
- 查询长度 < 3 时回退到 `LIKE 'x%'`（trigram 无法匹配 <3 字符）；
- 结果内可直接 `play_track` / `enqueue_next`，不跳转。

### 6.5 增量扫描
见 ⑤。要点：
- `notify` + `notify-debouncer-full` 500ms 去抖，按 path 聚合；
- 过滤临时文件（`*.tmp`、`~$*`、`.part`）；
- 重命名识别为"移动"而非"删除+新增"，**保留 track.id 与歌单/收藏关系**；
- 前端按变更 id 局部刷新，不重拉整表。

---

## 7. 播放引擎内部管线（补充说明）

```
┌─────────────── 解码线程（std::thread，阻塞 IO） ───────────────┐
│  Decoder::open(path)                                            │
│  loop:                                                          │
│    if generation != current → break（被新命令抢占）              │
│    buf = decoder.next_buffer()                                  │
│    if buf.is_none() → 标记 EOF                                  │
│    ring.push(buf)   ← rtrb 无锁 SPSC，容量 = 约 2 秒音频         │
└───────────────────────────────┬─────────────────────────────────┘
                                │  rtrb (SPSC, lock-free)
┌───────────────────────────────▼─────────────────────────────────┐
│  音频回调线程（cpal / WASAPI，实时优先级，禁止阻塞）              │
│  loop:                                                          │
│    n = ring.pop_into(&mut scratch)   ← 不足则补零（underrun）    │
│    dsp.process(&scratch, &mut out)   ← EQ → stretch → resample  │
│                                          → gain → limiter → fade │
│    sink(&out)                                                     │
│    samples_written += n  ← 原子计数，供 PositionEstimator 使用   │
└─────────────────────────────────────────────────────────────────┘
```

**Underrun 策略：** ring 不足时补零并记录 `underrun_count`；连续 3 次 underrun 时触发 `playback://error`（`code: "audio_underrun"`），UI 提示"播放卡顿"。

**响度归一化时机：** 播放某曲目前，从 `track.loudness_lufs` 读值（若为 NULL 则在后台线程用 ebur128 现场测量并回写 DB，首次播放该曲会有约 200-500ms 的额外准备，但不阻塞出声——先按 0dB 播放，测完再平滑过渡）。

---

## 8. 性能设计：逐条满足 PRD 4.1 基线

| 基线指标 | 技术手段 | 验证方式 |
| --- | --- | --- |
| **冷启动 < 2s** | ① 前端产物全部内联进 exe（Tauri 静态资源），无网络请求；② 路由懒加载，首屏只加载 MainLayout + SongsView；③ **DB 打开与 PRAGMA 设置在 `setup` 之前完成**（约 20ms）；④ 视图计数用索引覆盖 `COUNT(*)`（10 万行 <10ms）；⑤ **扫描器与文件监控延迟到首屏渲染完成后 500ms 再启动**；⑥ 不在启动路径做封面提取、不做 FTS 重建；⑦ 日志异步写文件 | 用 `Instant::now()` 打点：从进程启动到前端 `app-ready` 事件；10 万首库、SSD、冷缓存（清 OS 文件缓存）实测 |
| **1 万行列表 ≥ 55FPS** | ① `@tanstack/vue-virtual` 固定行高 44px（不测量 DOM，避免 layout thrash）；② **前端只持有 ≤2000 行滑动窗口**；③ 行组件 `v-memo` + `shallowRef`（避免深层响应式代理）；④ 封面 `loading="lazy"` + 固定尺寸（无 layout shift）；⑤ 关闭斑马纹与 hover 过渡动画（`transition: none`）；⑥ CSS `contain: strict`；⑦ 滚动事件 passive；⑧ 快速拖动时丢弃中间未命中的分页请求 | Chrome DevTools Performance 面板录制滚动 1 万行，统计 FPS；目标 p95 帧时间 < 18ms |
| **常驻内存 ≤ 300MB** | ① 封面不入库、不常驻，Rust 侧 moka LRU 硬上限 **64MB**；② 前端滑动窗口 ≤2000 行（≈2MB）；③ SQLite `cache_size = 64MB`（可按实测下调到 32MB）；④ ring buffer 固定 2 秒（44.1k×2ch×4B×2s ≈ 0.7MB）；⑤ 解码 buffer 复用，不重复分配；⑥ 不缓存全量 Track 对象（列表用轻量 DTO）；⑦ WebView2 进程本身约 100-150MB（不可控，通过减小页面 DOM 数量间接降低）；⑧ 定期 `PRAGMA shrink_memory` | 任务管理器 / Process Explorer 采样：10 万首库、播放中、浏览 5 分钟后取峰值 |
| **空闲 CPU < 1%（播放中 < 5%）** | ① 位置事件 250ms 一次而非每帧；② 播放位置用墙钟估算，不做音频回调内计时；③ 无轮询定时器（文件监控是事件驱动）；④ 空闲时暂停 250ms 位置事件；⑤ DSP 链只在播放时运行；⑥ 扫描/封面提取用独立线程池且空闲时零开销；⑦ 均衡器 10 个 biquad × 2 通道 × 48k 采样 ≈ 96 万次乘加/秒，CPU 占用 <0.3% | 任务管理器采样 60 秒取平均 |
| **10 万首全量扫描 < 3min（8 线程）** | ① walkdir 流式遍历 + rayon 8 线程解析（流水线，不等遍历结束）；② `ParseOptions::read_cover_art(false)` 跳过封面解析（最大单项提速）；③ 封面提取延后到扫描完成后；④ 500 行一批事务提交；⑤ prepared statement 复用；⑥ 写入期不做 FTS 逐行触发器，改批量显式同步；⑦ `synchronous=NORMAL` + WAL；⑧ 扫描可取消 | 用脚本生成 10 万个 MP3（可复制同一文件改名 + 改标签），NVMe 上实测 |
| **搜索 300ms 内返回** | ① FTS5 trigram 索引（10 万行 <50ms）；② 单次查询 JOIN 取 artist/album（避免 N+1）；③ 前端 120ms debounce；④ `limit ≤ 200`；⑤ 查询期间不阻塞写（WAL） | 用 `elapsed_ms` 字段在 UI 显示；自动化测试断言 <300ms |
| **播放启动延迟 < 300ms** | ① **输出流常驻，切歌不重建**；② 解码在独立线程，预读 4 个 packet；③ 播放期只查 SQLite 主键（<1ms）；④ 不做封面/标签重解析；⑤ 队列与模式计算为内存操作 | 从 `play_track` 调用到首个音频回调触发的耗时打点 |
| **拖动进度 200ms 内恢复出声** | ① 流不重建；② `SeekMode::Accurate` + 预读 2~3 packet；③ 10ms 淡出/淡入替代硬切；④ DSP 状态重置（避免残留爆音）；⑤ seek 失败回退 `Coarse` | 从 `playback_seek` 调用到音频回调输出非零样本的耗时打点 |

**性能预算分配（内存 300MB）：**
| 项 | 预算 |
| --- | --- |
| WebView2 进程（主 + 渲染 + GPU） | 140 MB |
| Rust 主进程（代码 + 栈 + 堆） | 35 MB |
| SQLite page cache | 48 MB |
| 封面 LRU | 48 MB |
| ring buffer + 解码 buffer | 4 MB |
| 扫描期临时（增量扫描时） | 25 MB |
| **合计** | **300 MB** |

> 扫描期峰值允许短暂超出（+30MB），扫描结束后回落。

---

## 9. 任务列表（有序、按依赖排列）

> 共 5 个任务。T01 是基础设施；T02/T03/T04 相互独立，可并行；T05 依赖前三个。
> 每个任务标注：涉及文件 / 产出物 / 验收方式 / 前置依赖。

---

### T01 · 项目基础设施与交付管线

**优先级：** P0　**依赖：** 无

**涉及文件：**
```
package.json
pnpm-lock.yaml
tsconfig.json
tsconfig.node.json
vite.config.ts
index.html
.gitignore
README.md
src/main.ts
src/App.vue
src/styles/tokens.css
src/styles/base.css
src/styles/themes.css
src/types/models.ts
src/types/ipc.ts
src/api/ipc.ts
src-tauri/Cargo.toml
src-tauri/build.rs
src-tauri/tauri.conf.json
src-tauri/tauri.windows.conf.json
src-tauri/capabilities/default.json
src-tauri/icons/*
src-tauri/src/main.rs
src-tauri/src/lib.rs
src-tauri/src/app.rs
src-tauri/src/error.rs
src-tauri/src/config.rs
src-tauri/src/logging.rs
src-tauri/src/state.rs
src-tauri/src/dto/mod.rs
src-tauri/src/dto/track.rs
src-tauri/src/dto/album.rs
src-tauri/src/dto/artist.rs
src-tauri/src/dto/playlist.rs
src-tauri/src/dto/playback.rs
src-tauri/src/dto/scan.rs
src-tauri/src/dto/search.rs
src-tauri/src/dto/settings.rs
src-tauri/src/dto/view.rs
src-tauri/src/commands/mod.rs
.github/workflows/ci.yml
.github/workflows/release.yml
scripts/build-portable.mjs
scripts/check-offline.mjs
scripts/gen-icons.mjs
```

**产出物：**
1. 可编译运行的空壳应用：窗口能打开，Vue 挂载成功，`get_version` 命令可调用并返回。
2. 完整的 DTO 类型定义（Rust + TS 双侧对齐），后续任务直接引用，不再改动。
3. `AppError` 错误体系 + 前端错误归一化。
4. CSP、capabilities、`tauri.conf.json`（含 `fileAssociations`、`webviewInstallMode`）配置完成。
5. CI 工作流（typecheck / cargo check / clippy / fmt / test / 离线检查）。
6. Release 工作流（云端编译 + 绿色版 zip + NSIS 安装包 + 上传 Release）。
7. 便携模式检测（exe 同目录 `portable.flag`）。

**验收方式：**
- `pnpm tauri dev` 能启动并显示空壳界面；
- `pnpm typecheck` 与 `cargo clippy -- -D warnings` 全绿；
- `scripts/check-offline.mjs` 在空项目上通过；
- **在 GitHub Actions 上跑一次 `release.yml`（手动触发），能下载到 `*-portable.zip` 和 `*-setup.exe`；在**没有安装 Rust/Node 的干净 Windows 机器**上解压 zip 双击 exe 能启动**（这是本任务最关键的验收）。

---

### T02 · 数据层与扫描管线

**优先级：** P0　**依赖：** T01

**涉及文件：**
```
src-tauri/src/db/mod.rs
src-tauri/src/db/pool.rs
src-tauri/src/db/schema.rs
src-tauri/src/db/migrations.rs
src-tauri/src/db/track_repo.rs
src-tauri/src/db/album_repo.rs
src-tauri/src/db/artist_repo.rs
src-tauri/src/db/playlist_repo.rs
src-tauri/src/db/history_repo.rs
src-tauri/src/db/search_repo.rs
src-tauri/src/db/view_repo.rs
src-tauri/src/db/settings_repo.rs
src-tauri/src/library/mod.rs
src-tauri/src/library/scanner.rs
src-tauri/src/library/walker.rs
src-tauri/src/library/tagger.rs
src-tauri/src/library/tag_normalizer.rs
src-tauri/src/library/cover_store.rs
src-tauri/src/library/watcher.rs
src-tauri/src/library/lrc.rs
src-tauri/src/library/pinyin.rs
src-tauri/src/library/dedupe.rs
src-tauri/src/library/missing.rs
src-tauri/src/commands/library_cmds.rs
src-tauri/src/commands/playlist_cmds.rs
src-tauri/src/commands/search_cmds.rs
src-tauri/src/commands/settings_cmds.rs
src-tauri/src/desktop/cover_protocol.rs
src-tauri/src/desktop/cli.rs
src/api/library.ts
src/api/playlist.ts
src/api/search.ts
src/api/settings.ts
src/api/events.ts
src/stores/library.ts
src/stores/playlist.ts
src/stores/search.ts
src/stores/settings.ts
src/composables/useVirtualList.ts
src/components/library/VirtualList.vue
src/components/common/ScanProgress.vue
src/utils/lrc.ts
```

**产出物：**
1. 完整 SQLite schema + 迁移 + 读池/单写线程。
2. 全量扫描、增量扫描、指定路径扫描、取消、进度上报。
3. 标签读取 + 中文乱码修复 + sort key + 拼音首字母。
4. 封面提取（内嵌 → 同目录 cover/folder → 生成占位）落盘缓存 + `cover://` 协议 + LRU。
5. FTS5 trigram 搜索。
6. 服务端视图 + keyset 游标分页。
7. 歌单 CRUD、M3U 导入导出、播放历史、缺失文件、重复检测。
8. 文件监控（notify + debouncer）。
9. 前端：库/歌单/搜索/设置 store、虚拟滚动数据源封装。

**验收方式：**
- 单元测试：`tag_normalizer` 对 20 组 GBK/GB18030/UTF-8/混合样本的修复结果；`view_repo` 游标分页在 0/1/边界行数下的正确性；
- 集成测试：造 1000 个文件（含中英文混排标签、缺失标签、损坏文件、GBK 标签），全量扫描后核对入库数量、标签正确性；
- **性能测试：造 10 万个 MP3，8 线程全量扫描耗时 < 180s（必须写进 CI 的 nightly job）**；
- **搜索测试：10 万首库下随机 50 个关键词，`elapsed_ms` 全部 < 300ms**；
- 增量测试：新增/修改/删除/重命名各 10 个文件，5 秒内库状态正确，重命名后收藏与歌单关系保留；
- 封面测试：`cover://` 协议返回正确图片，LRU 内存占用不超过上限。

---

### T03 · 音频播放引擎

**优先级：** P0　**依赖：** T01

**涉及文件：**
```
src-tauri/src/audio/mod.rs
src-tauri/src/audio/engine.rs
src-tauri/src/audio/queue.rs
src-tauri/src/audio/decoder.rs
src-tauri/src/audio/decoder_symphonia.rs
src-tauri/src/audio/decoder_ape.rs
src-tauri/src/audio/backend.rs
src-tauri/src/audio/backend_cpal.rs
src-tauri/src/audio/backend_wasapi.rs
src-tauri/src/audio/ring.rs
src-tauri/src/audio/position.rs
src-tauri/src/audio/dsp/mod.rs
src-tauri/src/audio/dsp/biquad.rs
src-tauri/src/audio/dsp/equalizer.rs
src-tauri/src/audio/dsp/resampler.rs
src-tauri/src/audio/dsp/stretcher.rs
src-tauri/src/audio/dsp/loudness.rs
src-tauri/src/audio/dsp/limiter.rs
src-tauri/src/commands/playback_cmds.rs
src/api/playback.ts
src/stores/playback.ts
src/composables/useLyrics.ts
```

**产出物：**
1. 解码线程 + 无锁 ring buffer + cpal 输出回调的完整管线。
2. `Decoder` trait + symphonia 实现（MP3/FLAC/WAV/OGG/M4A）+ APE 适配。
3. `AudioBackend` trait + cpal 实现（+ WASAPI 独占实现 `[P2]`）。
4. 播放控制：播放/暂停/停止/seek/上一首/下一首/音量/静音。
5. 队列与四种播放模式（含 shuffle 顺序与种子持久化）。
6. DSP 链：10 段均衡器、重采样、变速不变调、响度归一化、限幅器、淡入淡出。
7. `PositionEstimator` + 250ms 位置事件。
8. 播放状态持久化（重启恢复）。
9. APE 支持 `[P1]`。

**验收方式：**
- 单元测试：biquad 频响（用已知增益的正弦波验证 1kHz ±12dB）；队列在四种模式下的 next/prev 序列；shuffle 不重复不遗漏；
- 集成测试：5 种格式各 5 个样本，全部能播放到结尾，无 underrun；
- **性能测试（必须自动化）**：播放启动延迟 < 300ms、seek 恢复出声 < 200ms（用音频回调计时打点，10 次取 p95）；
- 压力测试：连续快速切歌 200 次，无崩溃、无音频串流、无内存泄漏；
- 异常测试：文件被删除/损坏/设备拔出时给出明确错误，不崩溃、不静音挂死；
- APE 测试：≥20 个真实 APE 样本（含不同压缩级别）；不支持则降级为"可入库不可播放"并有明确 UI 标识。

---

### T04 · 界面与交互

**优先级：** P0　**依赖：** T01

**涉及文件：**
```
src/router/index.ts
src/composables/useShortcuts.ts
src/composables/useTheme.ts
src/composables/useContextMenu.ts
src/composables/useDragDrop.ts
src/utils/format.ts
src/utils/color.ts
src/utils/debounce.ts
src/components/layout/MainLayout.vue
src/components/layout/TopBar.vue
src/components/layout/SideNav.vue
src/components/layout/PlayerBar.vue
src/components/layout/RightDrawer.vue
src/components/library/TrackTable.vue
src/components/library/TrackRow.vue
src/components/library/AlbumGrid.vue
src/components/library/AlbumCard.vue
src/components/library/ArtistList.vue
src/components/library/ArtistCard.vue
src/components/library/SortHeader.vue
src/components/player/PlayControls.vue
src/components/player/ProgressBar.vue
src/components/player/VolumeSlider.vue
src/components/player/PlayModeButton.vue
src/components/player/CoverArt.vue
src/components/player/LyricsPanel.vue
src/components/player/QueuePanel.vue
src/components/player/NowPlaying.vue
src/components/player/MiniPlayer.vue
src/components/player/EqualizerPanel.vue
src/components/common/SearchBox.vue
src/components/common/ContextMenu.vue
src/components/common/Modal.vue
src/components/common/EmptyState.vue
src/components/common/Toast.vue
src/components/common/IconButton.vue
src/components/common/Skeleton.vue
src/components/common/TagEditor.vue
src/components/settings/SettingsTabs.vue
src/components/settings/GeneralSettings.vue
src/components/settings/LibrarySettings.vue
src/components/settings/PlaybackSettings.vue
src/components/settings/EqualizerSettings.vue
src/components/settings/ShortcutSettings.vue
src/components/settings/AppearanceSettings.vue
src/components/settings/AboutSettings.vue
src/views/SongsView.vue
src/views/AlbumsView.vue
src/views/AlbumDetailView.vue
src/views/ArtistsView.vue
src/views/ArtistDetailView.vue
src/views/FavoritesView.vue
src/views/PlaylistDetailView.vue
src/views/SearchView.vue
src/views/NowPlayingView.vue
src/views/SettingsView.vue
src/views/MiniView.vue
src/stores/ui.ts
```

**产出物：**
1. 三段式布局（48px 顶栏 / 200px 左导航 / 内容区 / 72px 播放条 / 320px 右抽屉），严格按 PRD 5.1 的尺寸。
2. 深浅色主题（`#121212` / `#1DB954` 等 PRD 指定色值），一键切换即时生效。
3. 歌曲/专辑/艺术家三视图 + 详情页 + 收藏页 + 歌单详情 + 搜索页 + 正在播放 + 设置页。
4. 虚拟滚动表格（列头排序、多选、键盘导航）。
5. 播放条、进度条拖动、歌词面板、队列面板。
6. 右键菜单（歌曲/专辑/空白处三套）。
7. 应用内快捷键（PRD 5.3 全部 11 项）。
8. 拖拽导入（外部文件 + 内部行拖拽）。
9. 均衡器面板、迷你模式、元数据编辑器 `[P1]`。

**验收方式：**
- **性能：1 万行歌曲列表滚动 ≥ 55FPS（DevTools 录制，必须写进验收报告）**；
- 视觉：与 PRD 5.4 色值/圆角/字号逐项核对；深浅主题截图对比；
- 交互：PRD 5.3 的 11 个快捷键逐个验证；右键菜单三套逐项验证；
- 无障碍：列表上下键选择、回车播放、Delete 移除；
- 空状态：无音乐源、无搜索结果、无歌单三种空态有引导文案；
- 内存：浏览全部视图 5 分钟后内存不持续增长。

---

### T05 · 系统集成、性能验收与交付

**优先级：** P0　**依赖：** T02、T03、T04

**涉及文件：**
```
src-tauri/src/desktop/mod.rs
src-tauri/src/desktop/tray.rs
src-tauri/src/desktop/hotkeys.rs
src-tauri/src/desktop/window.rs
src-tauri/src/commands/system_cmds.rs
src-tauri/windows/installer.nsh
src-tauri/tauri.conf.json
src-tauri/tauri.windows.conf.json
src-tauri/capabilities/default.json
.github/workflows/release.yml
scripts/build-portable.mjs
scripts/check-offline.mjs
README.md
docs/02-ARCHITECTURE.md
```

**产出物：**
1. 系统托盘（图标、菜单：播放/暂停/上一首/下一首/退出；关闭窗口行为选择与记忆）。
2. 全局热键（可自定义、可禁用）`[P1]`。
3. 文件关联（5 种格式 + APE）+ 资源管理器右键菜单 + 单实例 + 命令行参数。
4. 迷你模式窗口 `[P1]`。
5. 开机自启。
6. **性能基线实测报告**（§8 全部 8 条指标）。
7. **零联网验证报告**（Wireshark 抓包）。
8. **最终交付物**：`LocalMusicPlayer-<ver>-windows-x64-portable.zip` + `LocalMusicPlayer-<ver>-x64-setup.exe` + `使用说明.txt`（含 SmartScreen 放行指引）。

**验收方式：**
- **性能：PRD 4.1 的 8 条基线在 10 万首库下全部达标，输出实测报告（每条含测试方法、实测值、目标值）**；
- **零联网：Wireshark 抓包零外网连接（PRD 成功标准第 4 条）**；
- **稳定性：关闭/强制退出后重启，歌单、收藏、播放模式、音量、主题、上次播放位置与队列完整恢复（PRD 成功标准第 5 条）**；
- 桌面集成：托盘菜单 4 项可用；文件关联双击能打开并播放；右键菜单项存在；全局热键在应用最小化时可用；
- **交付：在没有 Rust / Node / VC++ 运行库的干净 Windows 10 与 Windows 11 虚拟机上，绿色版 zip 解压双击即可运行；安装包可离线安装**；
- PRD 成功标准第 1 条：1000+ 首含中英文混排标签的文件夹，全程无联网完成扫描、浏览、播放。

---

### 任务依赖图

```mermaid
graph LR
    T01["T01 项目基础设施<br/>与交付管线<br/>P0"]
    T02["T02 数据层<br/>与扫描管线<br/>P0"]
    T03["T03 音频播放引擎<br/>P0"]
    T04["T04 界面与交互<br/>P0"]
    T05["T05 系统集成<br/>性能验收与交付<br/>P0"]

    T01 --> T02
    T01 --> T03
    T01 --> T04
    T02 --> T05
    T03 --> T05
    T04 --> T05

    style T01 fill:#1DB954,color:#000
    style T02 fill:#181818,stroke:#1DB954,color:#fff
    style T03 fill:#181818,stroke:#1DB954,color:#fff
    style T04 fill:#181818,stroke:#1DB954,color:#fff
    style T05 fill:#181818,stroke:#1DB954,color:#fff
```

**并行建议：** T02 / T03 / T04 在 T01 完成后可由三名工程师并行推进（它们之间的接口已在 T01 的 DTO 中固化）。T05 需要全部完成后才能开始。

---

## 10. 依赖清单

### 10.1 Rust（`src-tauri/Cargo.toml`）

> 版本核实时间 2026-12-18，来源 crates.io API。

```toml
[package]
name = "local-music-player"
version = "0.1.0"
edition = "2021"
rust-version = "1.91"          # notify 9.0.0 的 MSRV

[build-dependencies]
tauri-build = { version = "=2.8.1", features = [] }

[dependencies]
# ---- 桌面外壳 ----
tauri = { version = "=2.13.1", features = ["tray-icon", "image-png"] }
tauri-plugin-single-instance  = "=2.5.5"
tauri-plugin-window-state     = "=2.5.1"
tauri-plugin-dialog           = "=2.9.0"
tauri-plugin-opener           = "=2.7.3"
tauri-plugin-global-shortcut  = "=2.4.1"   # [P1]
tauri-plugin-autostart        = "=2.7.0"   # [P1]
tauri-plugin-log              = "=2.10.2"

# ---- 音频 ----
cpal       = "=0.18.2"                                   # 音频输出（默认后端）
wasapi     = "=0.28.0"                                   # WASAPI 独占 [P2]
symphonia  = { version = "=0.6.1", default-features = false, features = [
    "mp3", "aac", "alac", "isomp4",      # M4A / MP3 / ALAC（默认不开启，必须显式）
    "flac", "wav", "pcm", "ogg", "vorbis",
    "aiff", "caf", "adpcm", "mp1", "mp2",
    "all-meta", "opt-simd",
] }
ape-decoder = "=0.3.2"                                   # APE 解码 [P1]（待验证）
rubato      = "=5.1.1"                                   # 重采样
wsola       = "=0.3.0"                                   # 变速不变调
ebur128     = "=0.1.11"                                  # 响度测量
rtrb        = "0.3"                                      # 无锁 SPSC ring buffer

# ---- 元数据 / 图像 ----
lofty       = "=0.26.0"
image       = { version = "=0.25.10", default-features = false, features = ["jpeg", "png", "webp"] }
encoding_rs = "=0.8.44"                                  # GBK/GB18030 解码

# ---- 存储 ----
rusqlite    = { version = "=0.44.0", features = ["bundled"] }   # bundled 自带 FTS5
blake3      = "=1.8.9"                                   # 路径哈希 / 文件部分哈希

# ---- 扫描 / 并发 ----
walkdir     = "=3.1.1"
rayon       = "=1.12.0"
notify      = "=9.0.0"
notify-debouncer-full = "=0.8.0"
crossbeam-channel    = "=0.5.17"
parking_lot = "=0.13.0"
moka        = { version = "=0.12.16", features = ["sync"] }      # 封面 LRU

# ---- 基础 ----
serde       = { version = "=1.0.230", features = ["derive"] }
serde_json  = { version = "1", features = ["raw_value"] }
tokio       = { version = "=1.54.2", features = ["rt-multi-thread", "sync", "fs", "macros"] }
thiserror   = "=2.0.21"
anyhow      = "=1.0.105"
tracing     = "=0.1.45"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
tracing-appender   = "0.2"
dirs        = "=7.0.0"

[dev-dependencies]
tempfile    = "3"
criterion   = "0.5"     # 性能基准测试

[profile.release]
opt-level     = 2       # 音频 DSP 热点需要优化，不能用 "z"
lto           = "thin"
codegen-units = 1
panic         = "abort"
strip         = "symbols"
rpath         = false
```

**明确不引入的依赖（零联网）：**
`reqwest` / `hyper` / `ureq` / `curl` / `tokio-tungstenite` / `awc` / `surf` / `tauri-plugin-http` / `tauri-plugin-updater` / `rubberband`（GPL）

**`cargo-deny` 配置（`src-tauri/deny.toml`）要点：**
```toml
[bans]
multiple-versions = "warn"
deny = [
    { name = "reqwest" }, { name = "hyper" }, { name = "ureq" },
    { name = "curl" }, { name = "tokio-tungstenite" }, { name = "awc" },
    { name = "surf" }, { name = "openssl" },
]
```

### 10.2 前端（`package.json`）

> 版本核实时间 2026-12-18，来源 npm registry。

```json
{
  "name": "local-music-player",
  "private": true,
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "vite",
    "build": "vue-tsc --noEmit && vite build",
    "preview": "vite preview",
    "typecheck": "vue-tsc --noEmit",
    "tauri": "tauri",
    "check:offline": "node scripts/check-offline.mjs"
  },
  "dependencies": {
    "vue": "^3.5.48",
    "vue-router": "^5.7.5",
    "pinia": "^4.1.1",
    "@tanstack/vue-virtual": "^3.14.3",
    "@tauri-apps/api": "^2.13.0",
    "@tauri-apps/plugin-dialog": "^2.9.0",
    "@tauri-apps/plugin-opener": "^2.7.3",
    "@tauri-apps/plugin-global-shortcut": "^2.4.1",
    "@tauri-apps/plugin-autostart": "^2.7.0",
    "@tauri-apps/plugin-log": "^2.10.2"
  },
  "devDependencies": {
    "vite": "^8.4.4",
    "@vitejs/plugin-vue": "^6.1.2",
    "vue-tsc": "^3.4.3",
    "typescript": "npm:@typescript/typescript6@^6.0.2",
    "@tauri-apps/cli": "^2.13.1",
    "@types/node": "^22.12.0"
  }
}
```

> **⚠️ TypeScript 版本陷阱（已核实）：** `typescript` 的 npm `latest` 标签目前是 **7.1.2**（Go 原生编译器），但 **`vue-tsc` 3.4.3 仍依赖 TypeScript 6 的 JS 编程 API**（TS 7 移除了 `typescript/lib/tsc` 子路径导出）。直接装 `typescript@7` 会导致 `vue-tsc --noEmit` 报 `ERR_PACKAGE_PATH_NOT_EXPORTED`。因此必须用 npm 别名锁定到 TS6 兼容包：`"typescript": "npm:@typescript/typescript6@^6.0.2"`（实测 6.0.2 可用）。**这是本项目最容易踩的构建坑，务必按此配置。**

> **Node 版本要求：** Vite 8.4.4 要求 `node ^20.19.0 || >=22.12.0`。CI 用 Node 22 LTS 或 24 LTS。

### 10.3 依赖用途速查

| 依赖 | 用途 | 不可替代性 |
| --- | --- | --- |
| tauri | 桌面外壳、WebView 桥接 | 核心 |
| cpal | 音频设备输出 | 核心 |
| symphonia | 音频解码 | 核心（唯一纯 Rust 覆盖 5 格式的库） |
| lofty | 标签读写 | 核心 |
| rusqlite (bundled) | SQLite + FTS5 | 核心 |
| walkdir | 目录遍历 | 可换 `std::fs::read_dir` 递归（但代码更啰嗦） |
| rayon | 并行解析 | 核心（10 万首 3 分钟的关键） |
| notify + debouncer | 文件监控 | 核心 |
| moka | 封面 LRU | 可换手写 LRU |
| wsola | 变速不变调 | 可换 `timestretch` 0.17.0 |
| rubato | 重采样 | 核心 |
| ebur128 | 响度测量 | 可换手写（但标准实现更可靠） |
| encoding_rs | GBK 解码 | 核心（中文乱码修复） |
| blake3 | 路径/文件哈希 | 可换 `sha2` |
| image | 封面缩放 | 核心 |
| rtrb | 无锁 ring buffer | 可换手写 SPSC（但 rtrb 更可靠） |

---

## 11. 共享知识 / 跨文件约定

### 11.1 错误处理

- **Rust 侧**：统一 `AppResult<T> = Result<T, AppError>`。**禁止 `unwrap()` / `expect()` 出现在非测试代码中**（clippy `unwrap_used = "deny"`）。音频回调内**绝对禁止 panic**（`panic = "abort"` 会直接杀进程），必须 `match` 全部错误并降级为补零。
- **命令层**：`AppError` 序列化为 `{ code: String, message: String }`，`code` 为稳定的机器可读标识（`db` / `io` / `tag` / `decode` / `audio_device` / `file_not_found` / `invalid_argument` / `scan_in_progress` / `not_found` / `internal`）。前端按 `code` 决定 UI 行为（toast / 弹窗 / 静默）。
- **扫描期**：单个文件解析失败**不中断扫描**，计入 `failed` 并写 `tracing::warn!`，UI 在扫描结束后展示"跳过 N 个文件"。

### 11.2 日志

- 使用 `tracing` + `tracing-subscriber` + `tracing-appender`（文件滚动，保留 7 天，单文件 10MB）。
- 日志目录：`%APPDATA%\LocalMusicPlayer\logs\`（便携模式为 `<exe_dir>\data\logs\`）。
- 级别：release 默认 `info`；通过环境变量 `LMP_LOG=debug` 提升（仅本机，不联网）。
- **日志中禁止打印完整文件路径中的用户名部分**（脱敏：`C:\Users\<user>\...` → `C:\Users\***\...`），避免用户分享日志时泄露隐私。
- 音频回调内**不写日志**（会破坏实时性）。

### 11.3 配置与数据路径

| 项 | 默认路径 | 便携模式 |
| --- | --- | --- |
| 数据库 | `%APPDATA%\LocalMusicPlayer\library.db` | `<exe_dir>\data\library.db` |
| 封面缓存 | `%APPDATA%\LocalMusicPlayer\covers\` | `<exe_dir>\data\covers\` |
| 日志 | `%APPDATA%\LocalMusicPlayer\logs\` | `<exe_dir>\data\logs\` |
| 窗口状态 | `%APPDATA%\LocalMusicPlayer\.window-state.json` | `<exe_dir>\data\.window-state.json` |

**便携模式判定：** exe 同目录存在 `portable.flag` 文件（内容任意）。启动时检测，UI"关于"页显示当前模式。

**封面缓存目录结构：** `covers/<key[0..2]>/<key>_<size>.jpg`，`key` = blake3(源标识) 的 hex 前 32 字符。`size ∈ {180, 320, 640}`。JPEG 质量 85。

### 11.4 命名与类型约定

| 约定 | 说明 |
| --- | --- |
| Rust 结构体字段 | `snake_case` |
| Rust ↔ TS 边界 | 全部 `#[serde(rename_all = "camelCase")]`，TS 侧用 `camelCase` |
| 时间戳 | **统一 Unix 毫秒 `INTEGER`**，前端用 `number` |
| 时长 | **统一毫秒 `u64`**，字段名一律带 `_ms` 后缀 |
| 采样率/位率 | `u32`，单位 Hz / kbps（bitrate 存 bps，前端除 1000 显示） |
| 路径 | Rust `PathBuf`；跨边界用 `String`（Windows 统一 `\` 分隔，**入库前规范化：小写盘符 + 解析 `.`/`..` + 统一分隔符**） |
| 布尔 | SQLite 存 `INTEGER 0/1`，Rust `bool` |
| 命令名 | `snake_case`（Tauri 约定），TS 侧用字符串常量集中在 `src/types/ipc.ts` |
| 事件名 | `域://动作`（`playback://state`、`scan://progress`） |
| 枚举 | Rust `#[serde(rename_all = "lowercase")]`，TS 用字符串字面量联合类型 |

### 11.5 线程模型

| 线程 | 职责 | 约束 |
| --- | --- | --- |
| 主线程（Tauri） | 窗口/事件循环/命令分发 | 不得阻塞 >50ms |
| tokio 运行时 | 异步命令（扫描编排、批量 IO） | |
| rayon 线程池（≤8） | 标签解析、封面提取 | 扫描结束后空闲 |
| 解码线程（1 个） | 文件读取 + symphonia 解码 | 阻塞 IO，per-track 生命周期 |
| 音频回调线程 | 实时音频输出 | **禁止锁、禁止 IO、禁止 panic、禁止日志** |
| DB 写线程（1 个） | 所有写事务 | 通过 channel 串行化 |
| notify 线程 | 文件监控 | |

### 11.6 IPC 约定

- **唯一出口**：前端所有 `invoke` 必须经过 `src/api/*.ts`，组件内禁止直接 `import { invoke }`。
- **列表数据**：一律走 `open_view` + `query_view`，**禁止任何"获取全部歌曲"的命令**。
- **请求取消**：前端每次列表/搜索请求带 `seq`，响应回来先校验 `seq` 再应用。
- **二进制**：>64KB 的二进制数据一律走自定义协议或 `InvokeResponseBody::Raw`，不走 JSON。
- **错误**：前端 `api/ipc.ts` 统一 catch 并转为 `AppError` 对象，组件只处理 `code`。

### 11.7 零联网编码规范（CI 强制）

- Rust 代码中禁止出现 `reqwest`/`hyper`/`ureq`/`curl`/`std::net::TcpStream`（除 `127.0.0.1` 回环）。
- 前端代码中禁止 `fetch(`、`XMLHttpRequest`、`WebSocket`、`EventSource`、`navigator.sendBeacon`，**唯一例外**是 Tauri 注入的 `window.__TAURI_INTERNALS__.postMessage`（由 `@tauri-apps/api` 内部使用）。
- 禁止引入任何 CDN 资源（字体、图标、脚本一律本地打包）。字体使用系统字体栈：`"Microsoft YaHei", "Source Han Sans SC", "Inter", system-ui, sans-serif`。
- `scripts/check-offline.mjs` 在 CI 中扫描并阻断。

### 11.8 性能编码规范

- 列表行组件必须 `v-memo` 或 `shallowRef`，禁止深层响应式对象数组。
- 音频回调内不得分配堆内存（预分配 scratch buffer）。
- SQL 查询必须能在 `EXPLAIN QUERY PLAN` 中看到索引使用；新增查询需在 PR 中附执行计划。
- 扫描/解析热路径禁止 `String::clone` 整块路径；用 `&Path` / `&str`。

---

## 12. 成品交付方案

### 12.1 核心承诺

> **用户拿到成品后需要做什么：解压 zip，双击 `LocalMusicPlayer.exe`。不需要安装 Rust、Node、VC++ 运行库、.NET 或任何其他运行时。**

### 12.2 构建路径（全部在云端）

```
开发者 push tag v0.1.0
        │
        ▼
GitHub Actions: windows-latest runner
        │
        ├─ 1. actions/checkout
        ├─ 2. pnpm/action-setup + actions/setup-node (Node 22 LTS)
        ├─ 3. pnpm install --frozen-lockfile
        ├─ 4. dtolnay/rust-toolchain@stable (MSVC target)
        ├─ 5. swatinem/rust-cache（缓存 src-tauri/target）
        ├─ 6. pnpm typecheck（vue-tsc）
        ├─ 7. pnpm build（Vite → dist/）
        ├─ 8. cargo test --release（单测）
        ├─ 9. node scripts/check-offline.mjs（零联网检查）
        ├─ 10. RUSTFLAGS="-C target-feature=+crt-static" pnpm tauri build
        │        → target/release/LocalMusicPlayer.exe
        │        → target/release/bundle/nsis/LocalMusicPlayer_0.1.0_x64-setup.exe
        ├─ 11. node scripts/build-portable.mjs
        │        → dist-release/LocalMusicPlayer-0.1.0-windows-x64-portable.zip
        └─ 12. tauri-apps/tauri-action → 创建 Draft Release 并上传 3 个产物
```

**用户/团队成员只需从 GitHub Release 下载，不需要本地工具链。**

### 12.3 产物清单

| 产物 | 体积目标 | 内容 | 适用场景 |
| --- | --- | --- | --- |
| `LocalMusicPlayer-<ver>-windows-x64-portable.zip` | ≤ 30 MB | `LocalMusicPlayer.exe` + `使用说明.txt` + `portable.flag`（可选） | **双击即用**（推荐） |
| `LocalMusicPlayer-<ver>-x64-setup.exe` | ≤ 150 MB | NSIS 安装包（含 WebView2 离线安装器 127MB） | 需要文件关联/右键菜单/开机自启；或机器缺 WebView2 |
| `使用说明.txt` | — | SmartScreen 放行步骤、已知限制、版本信息 | 随 zip 一起 |

### 12.4 运行时依赖兜底矩阵

| 依赖 | Win11 | Win10 1809+（已装 2022-11 更新） | Win10 全新安装 / LTSC / Server | 兜底方案 |
| --- | --- | --- | --- | --- |
| **WebView2 运行时** | ✅ 预装 | ✅ 预装 | ❌ 可能缺失 | ① 装 `setup.exe`（内嵌离线安装器，**安装全程不联网**）；② 绿色版启动时检测，缺失则弹**本地**提示页说明如何手动安装（不自动下载） |
| **VC++ 运行库** | ✅ 不需要 | ✅ 不需要 | ✅ 不需要 | `-C target-feature=+crt-static` 静态链接 CRT |
| **.NET / Java / Node** | ✅ 不需要 | ✅ 不需要 | ✅ 不需要 | 无此依赖 |
| **Rust 工具链** | ✅ 不需要 | ✅ 不需要 | ✅ 不需要 | 云端编译 |
| **音频设备驱动** | 系统自带 | 系统自带 | 系统自带 | 无输出设备时 UI 提示"未检测到音频设备"，不崩溃 |

**WebView2 缺失时的本地提示页（`check_webview2` 命令）：**
- 文案：*「未检测到 Microsoft Edge WebView2 运行时。本程序需要它才能显示界面。」*
- 提供两个按钮：`[查看安装说明]`（打开本地 HTML 说明页，含官方下载地址的**文字**——用户可自行复制到浏览器下载，这不算程序联网） / `[退出]`。
- **程序自身不发起任何下载请求**。

### 12.5 代码签名与 SmartScreen

**现状：不签名。** 交付时必须包含以下用户指引（写进 `使用说明.txt`）：

```
【首次运行提示】
Windows 可能弹出"Windows 已保护你的电脑 / 未知发布者"。
这是因为本程序未购买商业代码签名证书，属于正常现象。

放行步骤：
1. 点击弹窗左下角的"更多信息"
2. 点击右下角的"仍要运行"

其他可能的情况：
· 浏览器拦截下载 → 在下载记录中选择"保留"
· 文件属性显示"此文件来自其他计算机" → 右键 → 属性 → 勾选"解除锁定" → 确定
· Windows 11"智能应用控制"阻止运行 → 设置 → 隐私和安全性 → Windows 安全中心
  → 应用和浏览器控制 → 智能应用控制 → 临时关闭（安装后可重新开启）
```

**未来可选（列为 P2，不阻塞 MVP）：** 购买 OV 代码签名证书（¥1500-3000/年）。注意：OV 签名后 SmartScreen 仍需累积下载量信誉才不再提示；EV 证书可立即通过。

### 12.6 体积优化清单

| 手段 | 预计收益 |
| --- | --- |
| `strip = "symbols"` | -30% exe |
| `lto = "thin"` + `codegen-units = 1` | -10% exe |
| 前端产物 gzip 预压缩（Vite `reportCompressedSize`） | 前端资源 -60% |
| 不打包图标字体（用内联 SVG） | -200KB |
| 不引入 UI 组件库（自写组件） | -1MB |
| image crate 只开 jpeg/png/webp | -2MB |
| `panic = "abort"` | -5% exe |

---

## 13. 版本核实来源

> 核实时间：**2026-12-18**。以下每条均通过实际 API/文档查询确认，非记忆。

| 项 | 核实值 | 来源 |
| --- | --- | --- |
| tauri | 稳定版 **2.13.1**；预发布 3.0.0-alpha.7（2026-12-13） | `crates.io/api/v1/crates/tauri`；`/versions` |
| tauri 2.13.1 依赖 | tauri-build ^2.8.1、tauri-macros ~2.8.1、tauri-runtime ~2.13.1、tauri-utils ~2.11.1；**reqwest 仅在 android/iOS 目标启用** | `crates.io/api/v1/crates/tauri/2.13.1/dependencies` |
| tauri-build | 2.8.1（2026-12-12） | `crates.io/api/v1/crates/tauri-build/versions` |
| tauri-plugin-single-instance | 2.5.5 | crates.io API |
| tauri-plugin-global-shortcut | 2.4.1 | crates.io API |
| tauri-plugin-window-state | 2.5.1 | crates.io API |
| tauri-plugin-dialog | 2.9.0 | crates.io API |
| tauri-plugin-opener | 2.7.3（2026-11-10，需 Rust ≥1.90，依赖 tauri ^2.12） | crates.io API + docs.rs |
| tauri-plugin-autostart | 2.7.0 | crates.io API |
| tauri-plugin-log | 2.10.2 | crates.io API |
| tauri-plugin-store | 2.5.1 | crates.io API |
| tauri-plugin-clipboard-manager | 2.5.0 | crates.io API |
| tauri-plugin-process | 2.4.0 | crates.io API |
| tauri-plugin-fs | 2.8.0 | crates.io API |
| tauri::tray | 需 crate feature `tray-icon`；提供 `TrayIcon` / `TrayIconBuilder` / `TrayIconId` / `TrayIconEvent` / `MouseButton` / `MouseButtonState` | `docs.rs/tauri/2.13.1/tauri/tray/` |
| tauri Builder 协议注册 | `register_uri_scheme_protocol` / `register_asynchronous_uri_scheme_protocol`；**Windows 下自定义协议 URL 形如 `http://<scheme>.localhost/<path>`** | `docs.rs/tauri/2.13.1/tauri/struct.Builder.html` |
| tauri DragDropEvent | v2 提供 `tauri://drag-drop` / `drag-enter` / `drag-over` / `drag-leave` 事件 | `v2.tauri.app` event 文档 |
| symphonia | **0.6.1**；29 个 feature，默认仅 adpcm/all-meta/flac/mkv/ogg/opt-simd/pcm/vorbis/wav；**mp3/aac/alac/isomp4 需显式开启**；**`ape` feature 仅为元数据（symphonia-metadata/ape），不解码 APE 音频** | `docs.rs/crate/symphonia/0.6.1/features` |
| lofty | **0.26.0**；支持 AAC/Ape/AIFF/DFF/DSF/FLAC/MP3/MP4/MPC/Opus/OggVorbis/Speex/WAV/WavPack；`ParseOptions` 含 `read_cover_art` / `read_properties` / `parsing_mode` / `max_junk_bytes` / `implicit_conversions`（**无编码选项**） | crates.io API + `docs.rs/lofty/latest/lofty/config/struct.ParseOptions.html` |
| rodio | 0.23.0（依赖 cpal ^0.18.2）；`source` 模块有 `BltFilter`/`Amplify`/`Limit`/`AutomaticGainControl`/`Speed`/`TrackPosition`/`SeekError`，**无多段 EQ、无不变调变速** | crates.io API + `docs.rs/rodio/0.23.0/rodio/source/` |
| cpal | **0.18.2**；**无法请求 WASAPI 独占/RAW 模式**（社区已知限制，cpal issue #1173/#1343） | crates.io API + 社区 ADR 引用 |
| wasapi | 0.28.0 | crates.io API |
| ape-decoder | **0.3.2**（2026-03-18，MIT OR Apache-2.0，MSRV 1.70，4901 行 Rust） | crates.io API |
| oxideav-ape | 0.0.5（2026-11-07，MIT，MSRV 1.95，声称 byte-exact） | crates.io API |
| rubato | 5.1.1 | crates.io API |
| ebur128 | 0.1.11 | crates.io API |
| wsola | **0.3.0**（2026-10-24，MIT，MSRV 1.87，纯 Rust 无 C，流式 API） | crates.io API |
| timestretch | 0.17.0（2026-11-24，MIT，host-driven streaming） | crates.io API |
| rubberband | 0.1.7 — **GPL-2.0-or-later，不采用** | crates.io API |
| libsonic | 0.1.0（2026-10-15，Apache-2.0，MSRV 1.88） | crates.io API |
| rusqlite | **0.44.0**；`bundled` feature → libsqlite3-sys ^0.41.0；**bundled 构建默认加 `-DSQLITE_ENABLE_FTS5`（另有 FTS3/JSON1/RTREE/STAT4/COLUMN_METADATA/DBSTAT_VTAB）** | `docs.rs/crate/rusqlite/0.44.0/features` + `libsqlite3-sys` build.rs 源码 |
| r2d2_sqlite | 0.38.0（与 rusqlite 0.44 的匹配**待验证**） | crates.io API |
| notify | **9.0.0**，MSRV 1.91；Windows 走 `ReadDirectoryChangesW` | `docs.rs/crate/notify/latest` |
| notify-debouncer-full | 0.8.0 | crates.io API |
| rayon | 1.12.0 | crates.io API |
| walkdir | 3.1.1 | crates.io API |
| jwalk | 0.9.0 — 描述已改为 "Use `dua-core` instead"，**不采用** | crates.io API |
| image | 0.25.10 | crates.io API |
| encoding_rs | 0.8.44 | crates.io API |
| blake3 | 1.8.9 | crates.io API |
| moka | 0.12.16 | crates.io API |
| tokio | 1.54.2 | crates.io API |
| serde | 1.0.230 | crates.io API |
| thiserror | 2.0.21 | crates.io API |
| anyhow | 1.0.105 | crates.io API |
| tracing | 0.1.45 | crates.io API |
| crossbeam-channel | 0.5.17 | crates.io API |
| parking_lot | 0.13.0 | crates.io API |
| dirs | 7.0.0 | crates.io API |
| windows | 0.101.0 | crates.io API |
| cargo-deny | 0.22.3 | crates.io API |
| iced / egui / slint / gpui | 0.14.0 / 0.38.1 / 1.19.1 / 0.3.0 | crates.io API |
| **WebView2 预装情况** | **Windows 11 预装；Windows 10 1803+ 且安装 2022 年 11 月更新后预装**。全新 Win10 / Windows Server / LTSC 可能缺失 | Microsoft Learn《分发应用和 WebView2 运行时》《WinUI 3 中的 WebView2》 |
| **WebView2 安装模式** | `skip` / `downloadBootstrapper`（默认，需联网）/ `embedBootstrapper`（+1.8MB，仍需联网）/ `offlineInstaller`（**+127MB，不需联网**）/ `fixedRuntime`（+180MB） | Tauri 官方 Windows Installer 文档 + `tauri_utils::config::WebviewInstallMode` |
| **Tauri 无 Windows 便携打包目标** | Tauri 不提供 portable bundle target，需从 `target/release` 自行组装 zip | 社区 ADR（ottid #0012） |
| **crt-static** | Rust MSVC 目标默认动态链接 CRT，需 `+crt-static` 才能免除 VC++ 运行库依赖 | Rust 官方文档（target-feature） |
| @tauri-apps/cli | 2.13.1 | npm registry `/@tauri-apps/cli/latest` |
| @tauri-apps/api | 2.13.0 | npm registry |
| vue | 3.5.48 | npm registry `/vue/latest` |
| vue-router | 5.7.5（peer: vue ^3.5.34, vite ^7.3.0\|\|^8.0.0） | npm registry |
| pinia | 4.1.1（peer: vue ^3.5.11, typescript >=5.6.0） | npm registry |
| vite | 8.4.4（engines: node ^20.19.0 \|\| >=22.12.0） | npm registry |
| @vitejs/plugin-vue | 6.1.2（peer: vue ^3.2.25, vite ^5\|\|^6\|\|^7\|\|^8） | npm registry |
| @tanstack/vue-virtual | **3.14.3**（依赖 @tanstack/virtual-core 3.22.1；peer: vue ^2.7.0 \|\| ^3.0.0） | npm registry |
| vue-tsc | 3.4.3（peer: typescript >=5.0.0） | npm registry |
| **typescript 兼容性** | npm `latest` = **7.1.2**（Go 原生，无 JS 编程 API）；**vue-tsc 3.4.3 仍需 TS6 JS API**，装 TS7 会报 `ERR_PACKAGE_PATH_NOT_EXPORTED`（`typescript/lib/tsc` 未导出） | npm registry + vuejs/language-tools#5381/#6124 |
| @typescript/typescript6 | 6.0.2（提供 TS6 API 的兼容包，bin 名 `tsc6`） | npm registry |

**待验证项（需工程师在实现期实测确认）：**
1. `ape-decoder` 0.3.2 对真实 APE 文件（3.99/3.97 多压缩级别）的解码正确性与性能；失败则换 `oxideav-ape` 0.0.5。
2. `r2d2_sqlite` 0.38.0 是否兼容 `rusqlite` 0.44.0；不兼容则自建读连接池。
3. `wsola` 0.3.0 在 0.5x / 2.0x 极端倍率下的音质与实时性（音乐信号 WSOLA 质量不如相位声码器，需试听评估）；不达标则换 `timestretch` 0.17.0。
4. Tauri 2.13.1 与 `tauri-plugin-opener` 2.7.3 的 `reveal_item_in_dir` 在 Win10 1809 上的行为。
5. `+crt-static` 与 `webview2-com` / `windows` crate 的兼容性（历史上有少量静态 CRT 兼容问题，需实测）。
6. `tauri-plugin-window-state` 2.5.1 与多窗口（迷你模式）的状态隔离。

---

## 14. 待明确事项与风险登记

### 14.1 待用户/产品拍板

| 编号 | 事项 | 架构师建议 | 影响 |
| --- | --- | --- | --- |
| A1 | **产品名称**（PRD Q1） | 建议「静听」或「本地音乐」，英文标识 `LocalMusicPlayer` | 影响 exe 名、窗口标题、托盘提示、注册表键、安装包名、数据目录名。**必须在 T01 开工前确定** |
| A2 | **APE 是否进 P0** | 建议 **P1**（PRD Q3 已如此建议）。P0 只保证 MP3/FLAC/WAV/OGG/M4A | 影响 T03 工作量（+2~4 天）与风险 |
| A3 | **是否需要"便携模式"** | 建议 **P0 就做**（成本极低：检测 `portable.flag` 切数据目录） | 影响 T01 |
| A4 | **均衡器是否进 P0** | PRD Q9 建议 P1。架构上 DSP 链在 T03 一次做全，**建议 T03 直接实现 EQ/变速/归一化**（增量成本低），UI 放 P1 | 影响 T03 范围 |
| A5 | **默认关闭行为** | PRD Q8：开机自启默认关、关闭按钮默认最小化到托盘（首次弹窗询问） | 影响 T05 |
| A6 | **界面语言** | PRD Q10：MVP 只做简体中文，架构预留 i18n | 影响前端文案组织方式（建议文案集中在 `src/i18n/zh-CN.ts`） |
| A7 | **数据目录位置** | PRD Q5：默认 `%APPDATA%`，便携模式 P2 → 架构师提升为 **P0**（因为"双击即用"的绿色版场景强烈需要） | 影响 T01 |
| A8 | **是否购买代码签名证书** | 建议 MVP 不买，交付时附 SmartScreen 指引 | 影响 T05 与交付体验 |

### 14.2 风险登记

| 编号 | 风险 | 概率 | 影响 | 缓解措施 | 责任任务 |
| --- | --- | --- | --- | --- | --- |
| R1 | **WebView2 在目标机器缺失** | 中 | 高（程序无法启动） | 安装包内嵌离线安装器；绿色版启动检测 + 本地提示页；交付说明写清 | T01 / T05 |
| R2 | **内存超过 300MB** | 中 | 高（违反硬指标） | 封面 LRU 硬上限；前端滑动窗口；SQLite cache 可调；实测后按需下调预算；必要时限制前端 DOM 数量 | T02 / T04 / T05 |
| R3 | **10 万首扫描超过 3 分钟** | 低 | 高（违反硬指标） | 流水线化遍历与解析；跳过封面解析；批量事务；若仍超标可考虑扫描期跳过 `read_properties`（时长延后补算） | T02 |
| R4 | **APE 解码不可用** | 中 | 中（P1 功能缺失） | 双库备选；不支持则降级为"可入库不可播放"并明确标识 | T03 |
| R5 | **wsola 音质不达标** | 中 | 中（P1 体验） | 换 `timestretch`；或限制变速范围到 0.8x–1.25x 并在 UI 说明 | T03 |
| R6 | **1 万行滚动不足 55FPS** | 中 | 高（违反硬指标） | 固定行高 + `v-memo` + `contain: strict` + 关闭动画 + 封面懒加载；必要时减少每行 DOM 节点数 | T04 |
| R7 | **SmartScreen 拦截导致用户放弃** | 高 | 中（交付体验） | 交付说明 + 截图指引；未来买 OV 证书 | T05 |
| R8 | **`+crt-static` 编译失败** | 低 | 高（阻塞交付） | 提前在 CI 验证；若失败则改为在安装包中携带 `vcruntime140.dll`（绿色版同样携带） | T01 |
| R9 | **TypeScript 7 装错导致 vue-tsc 失败** | 高 | 中（构建失败） | `package.json` 用 npm 别名锁 TS6；CI 显式断言 `vue-tsc --version` | T01 |
| R10 | **Tauri 3.0 稳定后 2.x 停止维护** | 低 | 低 | 锁 `=2.13.1`；3.x 稳定后评估迁移（API 变化主要在 alpha 阶段） | 持续 |
| R11 | **FTS5 trigram 索引体积过大** | 低 | 中（DB 文件膨胀） | 只索引 4 个字段；定期 `INSERT INTO track_fts(track_fts) VALUES('optimize')`；实测 10 万行索引大小（预估 30-60MB） | T02 |
| R12 | **中英文混排标签排序不符合直觉** | 中 | 低（体验） | `title_sort` 规则：去冠词 → 小写 → 汉字按拼音首字母分组；提供手动"排序字段"覆盖 | T02 |
| R13 | **notify 在超大目录树（>10 万文件）下事件风暴** | 中 | 中（CPU 飙高） | debouncer 500ms + 单次最多处理 500 个路径；超出部分排队并合并为一次增量扫描 | T02 |
| R14 | **封面提取拖慢扫描** | 中 | 中 | 扫描期 `read_cover_art(false)`；封面独立后台任务；UI 显示"封面提取中…"进度 | T02 |
| R15 | **播放中 CPU > 5%** | 低 | 中 | DSP 链优化（biquad 用 f64 但避免分支）；`opt-level = 2` 而非 `"z"`；避免每样本堆分配 | T03 |
| R16 | **用户误删音乐源导致数据丢失** | 低 | 高 | 移除文件夹时默认**不**删除曲目（需勾选）；删除歌单二次确认；DB 每日自动备份一份到 `library.db.bak` | T02 / T05 |

### 14.3 明确的架构红线（工程师不得违反）

1. **不得一次性把全量曲库传给前端。** 违反即内存与 FPS 基线同时失败。
2. **不得在音频回调内加锁、做 IO、写日志或 panic。** 违反即爆音或崩溃。
3. **不得在切换歌曲时重建音频输出流。** 违反即播放启动延迟超标。
4. **不得把封面二进制存入 SQLite 或常驻内存。** 违反即内存基线失败。
5. **不得引入任何网络客户端依赖。** 违反即零联网要求失败。
6. **不得在扫描期解析内嵌封面。** 违反即扫描耗时超标。
7. **不得使用 `OFFSET` 分页。** 违反即深页查询变慢。
8. **不得让用户机器需要安装 Rust / Node / VC++ 运行库。** 违反即交付要求失败。

---

## 附录 A：术语表

| 术语 | 含义 |
| --- | --- |
| 视图（View） | 服务端持有的一个排序/筛选后的曲目集合句柄，前端通过 viewId 分页拉取 |
| 游标（Cursor） | keyset 分页的定位标记 = `(sort_key, id)`，避免 `OFFSET` |
| 滑动窗口 | 前端持有的 ≤2000 行数据子集，随滚动位置移动 |
| generation | 引擎内部的单调递增版本号，用于作废过期的解码任务 |
| underrun | 音频回调取不到足够数据，输出补零，表现为爆音/卡顿 |
| RBJ biquad | Robert Bristow-Johnson 提出的双二阶滤波器系数公式，音频 EQ 标准做法 |
| LUFS | Loudness Units Full Scale，EBU R128 响度单位 |
| trigram | FTS5 分词器，按 3 字符滑窗建索引，支持任意子串匹配（适合中文） |
| WAL | SQLite Write-Ahead Logging，读写并发 |
| mojibake | 编码错误导致的乱码 |
| bundle / WebView2 | Tauri 打包 / Edge WebView2 运行时 |

## 附录 B：文档索引

| 文档 | 内容 |
| --- | --- |
| `docs/01-PRD.md` | 产品需求文档（上游输入） |
| `docs/02-ARCHITECTURE.md` | 本文档 |
| `docs/class-diagram.mermaid` | 核心类图（独立文件） |
| `docs/sequence-diagram.mermaid` | 5 张关键流程时序图（独立文件） |
