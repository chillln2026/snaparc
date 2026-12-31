<p align="center">
  <img src="assets/icon/snaparc.png" width="88" height="88" alt="SnapArc Logo" />
</p>

<h1 align="center">SnapArc</h1>

<p align="center">
  <strong>高颜值 · 低内存 · 高性能 · 单文件轻量</strong><br/>
  基于 Rust 打造的 Windows 10 原生桌面端解压缩软件
</p>

---

## 核心特性

### 1. 现代轻量 Win10 原生质感（拒绝 Electron / WebView）
- 主浏览界面基于 **纯原生 Win32 + Direct2D + DirectWrite + WIC** 打造，纯事件驱动 `GetMessageW` 消息循环（空闲 0% CPU，常驻内存 ~8 MB，单文件体积 <9 MB），中文排版清晰锐利、拒绝 WebView 高内存开销。
- 无边框自定义圆角窗口（Win10 `SetWindowRgn` / Win11 原生圆角），内置浅色天蓝渐变与暗色主题切换，自动跟随系统深浅色；支持从压缩包根目录向上切换浏览本地目录。
- 支持拖入压缩包浏览、拖入文件/文件夹快速打包、双击预览包内文件，以及原生文件/目录对话框与右键菜单操作。

### 2. 毫秒级「一键解压」与 Win10 一级右键菜单
- **HKCU 免管理员注册**：直接在 Windows 10 资源管理器一级右键菜单**置顶「一键解压 (SnapArc)」**，无需展开二级菜单、无需 Win11 MSIX 稀疏包，支持软件内一键注册与彻底卸载。
- **双行为切换**：支持设置双击压缩包默认「打开预览」或「直接一键解压」。
- **零弹窗极速通道**：`--quick-extract` 跳过主窗口初始化；**120ms 内完成的小包静默落盘退出**；耗时更长时弹出原生 **Win32 + Direct2D/DirectWrite 悬浮进度条**（冷启动 <15ms，内存 <6MB，同步 Win10 任务栏绿色进度 `ITaskbarList3`）。
- **智能解压与防覆盖**：单顶层目录直出当前路径，散落多文件自动创建同名目录（自动剥离 `.tar.gz`/`.tar.zst`/`.part01.rar` 复合后缀），冲突时自动递增编号防覆盖；支持多选文件 Named Pipe 聚合防重叠。
- **可配置后置动作**：支持“解压后自动打开并高亮目标文件夹”和“解压校验成功后通过现代 `IFileOperation` 将原压缩包（含全部分卷）移入回收站”。

### 3. 全格式静态引擎（零外置 `7z.dll` / 外部 CLI）
| 格式 | 浏览 | 解压 | 压缩 | 加密 | 关键特性 |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **ZIP** | ✓ | ✓ | ✓ | AES-256 / ZipCrypto | `zlib-rs` SIMD + Rayon 多核并行 + `FileExt::seek_read` 无锁并发读 + 老旧 GBK/GB18030 自动修复 |
| **7z** | ✓ | ✓ | ✓ | AES-256（含加密文件头） | 纯 Rust `sevenz-rust2` + 多核 LZMA2 |
| **TAR / GZ / ZST** | ✓ | ✓ | ✓ | — | 全链路流式处理 + TAR 单趟原子暂存智能解压 + `zstdmt` 多线程压缩 |
| **RAR4 / RAR5** | ✓ | ✓ | 只读 | `-p` / `-hp` + 分卷 | 纯 Rust `unrar-rs`（独立 `snaparc-rar` crate + `rar` Cargo feature 默认开启） |

### 4. 低内存与 Windows 10 NTFS 专项优化
- **48 字节/节点 Flat Arena 虚拟文件树**：左孩子右兄弟链表 + 单一连续文件名字符串池，50 万文件仅占用 ~30 MB 内存，配合 `mimalloc` 全局分配器与 120fps 虚拟列表流畅滚动。
- **NTFS 万级小文件优化**：目录拓扑去重预创建（写入阶段零 `create_dir_all`）、全链路 `\\?\` 长路径、按父目录聚簇派发降低目录锁竞争、≤256 KB 小文件单次落盘、大文件预分配连续簇与同句柄时间戳回写。
- **安全防护**：全格式统一执行 **Zip Slip** 路径穿越拦截与 Windows 保留设备名/非法字符消毒。

---

## Workspace 架构

```text
snaparc/
├── apps/snaparc/            # 单文件入口（mimalloc、零开销 CLI 路由、嵌入图标）
├── crates/
│   ├── snaparc-core/        # Arena 虚拟文件树、Zip Slip 防护、GBK 修复、智能解压规划、NTFS 写入器
│   ├── snaparc-zip/         # 多核并行 ZIP 引擎 (zip + zlib-rs + rayon)
│   ├── snaparc-7z/          # 纯 Rust 7z 引擎 (sevenz-rust2)
│   ├── snaparc-tar/         # 流式 TAR / TAR.GZ / TAR.ZST / GZ / ZST 引擎
│   ├── snaparc-rar/         # 独立解耦 RAR 只读模块 (unrar-rs, Cargo feature `rar`)
│   ├── snaparc-engine/      # Magic Bytes 格式嗅探、单趟 TAR 暂存与统一任务调度
│   ├── snaparc-win/         # Win10 一级右键菜单、Acrylic/DWM、D2D1 极速悬浮条、回收站、OLE 拖出
│   └── snaparc-ui/          # 纯原生 Win32 + Direct2D/DirectWrite 轻量主界面
├── installer/snaparc.iss    # Inno Setup 6 Windows 10 安装包脚本
└── .github/workflows/       # 手动/自动触发的 CI 测试与 Release 发布流水线
```

---

## 本地构建与测试（Windows 10 x64）

```powershell
# 运行全量单元测试与 Clippy 严格检查
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 编译单文件 Release 可执行文件（默认含 RAR5 只读支持）
cargo build --release -p snaparc --target x86_64-pc-windows-msvc

# 编译纯 MIT / Apache-2.0 版本（完全剔除 RAR 模块）
cargo build --release -p snaparc --no-default-features --target x86_64-pc-windows-msvc

# 使用 NSIS 或 Inno Setup 打包 Windows 10 安装程序
makensis -DAPP_VERSION=0.1.0 installer\snaparc.nsi
# 或 Inno Setup:
iscc /DAppVersion="0.1.0" installer\snaparc.iss
```

---

## GitHub Actions 手动触发 CI 与发布 Release

本仓库内置两个支持手动触发（`workflow_dispatch`）的工作流：

1. **手动构建与测试 (`CI Build & Test`)**
   - 在 GitHub 仓库 **Actions → CI Build & Test → Run workflow** 点击触发（可选是否构建 Windows 10 安装包测试产物）。
   - 自动运行 Linux 格式化与核心引擎测试 + Windows 10 MSVC Clippy / 全量测试 / 无 RAR 编译验证 / 端到端解压冒烟测试 / PE DLL 依赖校验 / 安装包构建。
2. **手动发布 Release 版本 (`Release Windows Installer & Portable`)**
   - 在 **Actions → Release Windows Installer & Portable → Run workflow** 中填写版本号（例如 `v0.1.0`）并触发（或直接推送 `v*.*.*` Tag）。
   - 自动完成测试门禁、编译单文件便携版与 Inno Setup Windows 10 安装包、生成 `SHA256SUMS.txt` 并发布至 GitHub Releases。

---

## 开源协议

- SnapArc 自身代码采用 **MIT OR Apache-2.0** 双许可（详见 [LICENSE-MIT](LICENSE-MIT)、[LICENSE-APACHE](LICENSE-APACHE)）。
- 默认启用的 `rar` 模块基于纯 Rust `unrar-rs`，仅提供只读浏览与解压，遵循 UnRAR 许可声明（详见 [LICENSE-UNRAR](LICENSE-UNRAR)）。使用 `--no-default-features` 可构建不含任何 UnRAR 条款的纯开源版本。
