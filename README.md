# 计算文件HASH（HashTool v2.0）

免安装、单文件的原生 Windows 小工具：把文件拖到程序图标（或窗口）上，立即计算并展示
**MD5 / SHA1 / SHA256 / SHA512**，同时自动把 **SHA256** 复制到剪贴板。

桌面上的 `计算文件HASH.exe` 就是编译好的成品（约 400 KB，不依赖 .NET、不依赖终端、不需要安装，只有一个 exe）。

---

## 为什么旧版慢？新版改了什么？

旧版（`legacy/计算文件HASH.原版.exe`，.NET Framework 4.0 控制台程序）慢在两处：

1. **窗口出现慢（主要原因）**：旧版是控制台程序。Windows 11 默认把控制台程序交给
   Windows Terminal 显示，拖文件到图标后，系统要先启动 .NET CLR，再拉起 Windows Terminal
   进程并创建窗口，实测窗口约 **1.5 秒**才出现（冷启动更慢）。
2. **计算慢**：旧版单线程依次喂给 4 个哈希算法，CPU 是串行瓶颈；且 Windows Terminal 的
   启动时间完全浪费在计算之前。

新版（v2.0）用 Rust 从零重写为 **原生 Win32 GUI 程序**：

- 不创建控制台、不经过 Windows Terminal、不加载 .NET 运行时；启动后直接创建原生窗口，
  实测**窗口可见约 0.06 秒（热启动）/ 0.15–0.25 秒（冷启动）**。
- **单次顺序读盘 + 4 个哈希线程并行**：4 MB 双缓冲预读（读下一块的同时 4 个线程并发哈希
  当前块），磁盘只读一遍；MD5 / SHA1 / SHA256 / SHA512 分别用专门优化的实现并行计算。
- 大文件进度、实时速度、结果卡片式展示；界面线程不阻塞，计算期间窗口始终可拖动/关闭。

### 本机实测（i5-11320H，Windows 11，300 MB 测试文件）

| 项目 | 旧版（.NET 控制台） | 新版（原生 GUI） |
| --- | --- | --- |
| 拖放后窗口可见 | 约 1.5 s（经 Windows Terminal） | 约 0.06 s（热）/ 0.15–0.25 s（冷） |
| 300 MB 四个哈希 + 复制 SHA256（从启动算起） | 2.97–3.31 s | 0.82 s（热）/ 1.09 s（冷） |
| 300 MB 纯计算耗时 | — | 0.70 s（约 428 MB/s） |

> 速度会随 CPU、SSD 以及文件是否已在系统缓存中而变化。8 MB 测试文件约 0.02–0.04 s。

---

## 使用方法

- **拖到桌面图标上**：把 1 个或多个文件拖到 `计算文件HASH.exe` 图标上，窗口立即弹出并开始计算。
- **双击打开**：只显示窗口和拖放提示（不自动弹出文件选择框）。此时可以直接把文件拖进窗口，
  或点击底部「选择文件…」按钮在对话框中选择一个或多个文件。
- 计算完成后：
  - 单文件：**SHA256 自动复制到剪贴板**；
  - 多文件：每行一条 `SHA256  文件名` 自动复制到剪贴板（与旧版行为一致）；
  - 点击任意一行哈希（MD5/SHA1/SHA256/SHA512）可单独复制该哈希；
  - 「复制 SHA256」按钮 / `Ctrl+C`：再次复制本批 SHA256。
- `Esc` 或「关闭」按钮关闭窗口；`PageUp/PageDown/Home/End`、鼠标滚轮或拖动右侧滚动条可浏览多个文件结果。
- 文件夹会被提示“跳过（这是文件夹）”，不存在的路径提示“找不到文件”，被独占锁定的文件会显示系统错误原因。

---

## 项目结构

```
HashTool/
├─ Cargo.toml / Cargo.lock      Rust 工程配置（锁定依赖版本）
├─ build.rs                     嵌入图标、清单、版本信息
├─ assets/
│   ├─ app.ico                  应用图标
│   └─ app.manifest             DPI 感知 / 通用控件 / asInvoker
├─ src/
│   ├─ main.rs                  Win32 窗口、自绘界面、事件、剪贴板、文件对话框
│   ├─ hashing.rs               工作线程、单次读盘 + 4 线程并行哈希流水线
│   └─ fmt.rs                   大小/速度/时间格式化、十六进制输出
├─ build/
│   └─ 计算文件HASH.exe         编译产物（部署到桌面的版本）
├─ build.ps1                    一键重新编译脚本
└─ legacy/
    ├─ Program.cs               从旧 exe 反编译还原的原始 C# 逻辑（C# 5 可编译）
    └─ 计算文件HASH.原版.exe     旧版可执行文件备份（SHA256 与替换前桌面原文件一致）
```

## 重新编译

环境：Rust（MSVC 工具链，`rustup` 默认安装即可）、Visual Studio Build Tools（提供链接器与资源编译器）、NASM（`ring` 汇编需要；本机已带）。之后在项目目录运行：

```powershell
powershell -ExecutionPolicy Bypass -File .\build.ps1             # 只生成 build\计算文件HASH.exe
powershell -ExecutionPolicy Bypass -File .\build.ps1 -DeployToDesktop  # 同时覆盖桌面上的 exe
```

产物是单个原生 exe，只依赖 Windows 自带的系统 DLL（kernel32 / user32 / gdi32 / shell32 / comdlg32 等），
CRT 静态链接，无需安装运行库。

## 哈希实现与验证

- MD5：`fast-md5`（x86_64 手写汇编核心，单核约 580 MB/s）
- SHA1：`sha1`（RustCrypto，SHA-NI 硬件加速，约 1.2–1.4 GB/s）
- SHA256：`sha2`（RustCrypto，SHA-NI，约 1.1 GB/s）
- SHA512：`ring`（汇编实现，约 470 MB/s，是当前四路并行时的速度上限）

已用以下数据与 Python `hashlib` / PowerShell `Get-FileHash` 的结果逐一核对，四个算法全部一致：
`abc`、空文件、8 MB 文件、300 MB 文件，以及含中文和空格的文件名、多文件混合（含文件夹/缺失路径/被占用文件）。

## 旧版源码

`legacy/Program.cs` 是依据旧 exe 的 IL 反编译还原的原始逻辑（控制台输出、颜色、进度、剪贴板与退出码行为均保留），
仅作对照与存档；新版 `src/` 是完全重写的实现，不依赖 .NET 或 `System.Windows.Forms`。
