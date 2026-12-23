# 静听（LocalMusicPlayer）

纯本地、零联网的 Windows 桌面音乐播放器。

- **技术栈**：Tauri 2 + Vue 3 + TypeScript + Rust
- **零联网**：依赖树无任何 HTTP 客户端；CSP 白名单不含外部源；CI 静态扫描阻断。程序运行期间不发起任何网络请求。
- **零运行时依赖**：成品 exe 静态链接 CRT，用户机器不需要 Rust / Node / VC++ 运行库 / .NET。
- **便携模式**：exe 同目录存在 `portable.flag` 时，数据目录切到 `<exe 目录>\data\`；否则使用 `%APPDATA%\LocalMusicPlayer\`。
- **纯AI编写**: 用workbuddy做的，花了作者8000积分（哭

## 目录结构

```
docs/                      设计文档（PRD / 架构 / 决策 / 类图 / 时序图）
src/                       前端（Vue 3 + TypeScript）
  api/ipc.ts               唯一 IPC 出口（invoke 封装、错误归一化、超时、seq 取消）
  types/models.ts          与 Rust DTO 一一对应的 TS 类型
  types/ipc.ts             命令名常量与参数/返回值类型映射
  styles/                  设计 token / 基础样式 / 主题
src-tauri/                 Rust 侧
  src/dto/                 跨边界数据结构（与 src/types/models.ts 对齐）
  src/error.rs             AppError 错误体系（序列化为 { code, message }）
  src/config.rs            路径解析与便携模式检测
  src/commands/mod.rs      命令注册汇总
scripts/                   gen-icons / check-offline / build-portable
.github/workflows/         ci.yml（PR 检查）、release.yml（云端编译与打包）
```

## 构建方式

**本项目全部在云端编译，开发者与用户都不需要安装 Rust。**

| 场景 | 命令 |
| --- | --- |
| 本地前端开发 | `pnpm install` → `pnpm dev`（浏览器预览） |
| 本地类型检查 | `pnpm typecheck` |
| 零联网静态检查 | `pnpm check:offline` |
| 重新生成图标 | `pnpm icons` |
| 触发正式发布 | push tag `v*`（`release.yml` 在 `windows-latest` 上编译并上传 Release 产物） |

产物：

| 产物 | 说明 |
| --- | --- |
| `LocalMusicPlayer-<ver>-windows-x64-portable.zip` | 绿色版：解压双击 `LocalMusicPlayer.exe` 即用（自带 `portable.flag`） |
| `LocalMusicPlayer_<ver>_x64-setup.exe` | NSIS 安装包：文件关联、右键菜单、开机自启；内嵌 WebView2 离线安装器（安装全程不联网） |

## 架构索引

| 文档 | 内容 |
| --- | --- |
| `docs/01-PRD.md` | 产品需求 |
| `docs/02-ARCHITECTURE.md` | 架构总览、数据模型、接口、任务列表、依赖清单、共享约定、交付方案 |
| `docs/03-DECISIONS.md` | 关键决策（D-01 产品名、D-02 云端编译、D-03 APE 优先级、D-04 便携模式） |
| `docs/class-diagram.mermaid` | 核心类图 |
| `docs/sequence-diagram.mermaid` | 关键流程时序图 |

## 已知限制

- 未购买商业代码签名证书，首次运行会触发 SmartScreen 提示，放行步骤见随包附带的 `使用说明.txt`。
- Windows 10 全新安装 / LTSC / Server 可能缺少 WebView2 运行时：装 `setup.exe`（内嵌离线安装器）或手动安装；程序自身不发起任何下载。

## 下载安装使用
- 下载release后，直接解压，进入dist-release目录，解压LocalMusicPlayer-0.1.0-windows-x64-portable.zip，进入解压后的目录后，双击运行LocalMusicPlayer.exe即可
- 运行后，拖拉拽形式导入本地的音乐即可

<img width="2007" height="1240" alt="image" src="https://github.com/user-attachments/assets/f62431d2-70ab-468b-8721-e0c12f5b09b8" />

