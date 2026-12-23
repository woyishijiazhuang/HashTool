// 从桌面 "计算文件HASH.exe" (HashTool.exe, .NET Framework 4.0) 反编译还原的原始逻辑，仅作存档/对照。
// 可用 C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe /target:exe /out:计算文件HASH.原版.exe Program.cs 重新编译。
using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Windows.Forms;

namespace HashTool
{
    internal class Program
    {
        [STAThread]
        private static int Main(string[] args)
        {
            try { Console.OutputEncoding = Encoding.UTF8; } catch { }
            try { Console.Title = "文件哈希计算  v1.0"; } catch { }

            List<string> files = new List<string>();
            foreach (string arg in args)
            {
                if (!string.IsNullOrEmpty(arg) && arg.Trim().Length > 0)
                    files.Add(arg.Trim().Trim('"'));
            }
            if (files.Count > 1 && File.Exists(string.Join(" ", files.ToArray())))
                files = new List<string>(new string[] { string.Join(" ", files.ToArray()) });

            if (files.Count == 0)
            {
                files.AddRange(PickFiles());
                if (files.Count == 0)
                    return 0;
            }

            string line = new string('=', 64);
            Console.ForegroundColor = ConsoleColor.DarkCyan;
            Console.WriteLine();
            Console.WriteLine(line);
            Console.ResetColor();
            Console.ForegroundColor = ConsoleColor.Cyan;
            Console.WriteLine("  文件哈希计算  v1.0   MD5 / SHA1 / SHA256 / SHA512");
            Console.ResetColor();
            Console.ForegroundColor = ConsoleColor.DarkCyan;
            Console.WriteLine(line);
            Console.ResetColor();

            List<string> shaList = new List<string>();
            int okCount = 0;
            int index = 0;
            foreach (string rawPath in files)
            {
                index++;
                Console.WriteLine();
                string path;
                try { path = Path.GetFullPath(rawPath); } catch { path = rawPath; }

                if (!File.Exists(path))
                {
                    if (Directory.Exists(path))
                    {
                        Console.ForegroundColor = ConsoleColor.Yellow;
                        Console.WriteLine("[" + index + "] 跳过（这是文件夹）: " + path);
                        Console.ResetColor();
                    }
                    else
                    {
                        Console.ForegroundColor = ConsoleColor.Red;
                        Console.WriteLine("[" + index + "] 找不到文件: " + path);
                        Console.ResetColor();
                    }
                    continue;
                }

                FileInfo fi = new FileInfo(path);
                Console.ForegroundColor = ConsoleColor.White;
                Console.WriteLine("[" + index + "/" + files.Count + "] " + fi.Name);
                Console.ResetColor();
                Console.ForegroundColor = ConsoleColor.DarkGray;
                Console.WriteLine("      路径: " + fi.FullName);
                Console.WriteLine("      大小: " + FormatSize(fi.Length) + " (" + fi.Length.ToString("N0") + " 字节)");
                Console.WriteLine("      修改: " + fi.LastWriteTime.ToString("yyyy-MM-dd HH:mm:ss"));
                Console.ResetColor();

                string md5, sha1, sha256, sha512;
                double seconds;
                try
                {
                    Compute(fi.FullName, out md5, out sha1, out sha256, out sha512, out seconds);
                }
                catch (Exception ex)
                {
                    Console.ForegroundColor = ConsoleColor.Red;
                    Console.WriteLine("      计算失败: " + ex.Message);
                    Console.ResetColor();
                    continue;
                }

                okCount++;
                Console.ForegroundColor = ConsoleColor.DarkGray;
                Console.WriteLine("      " + new string('-', 56));
                Console.ResetColor();
                Console.ForegroundColor = ConsoleColor.Gray;
                Console.WriteLine("      MD5     " + md5);
                Console.WriteLine("      SHA1    " + sha1);
                Console.ResetColor();
                Console.ForegroundColor = ConsoleColor.Green;
                Console.WriteLine("      SHA256  " + sha256);
                Console.ResetColor();
                Console.ForegroundColor = ConsoleColor.Gray;
                Console.WriteLine("      SHA512  " + sha512);
                Console.ResetColor();
                Console.ForegroundColor = ConsoleColor.DarkGray;
                Console.WriteLine("      " + new string('-', 56));

                string speed = "";
                if (seconds > 0.01 && fi.Length >= 1048576)
                    speed = "，" + ((double)fi.Length / 1048576.0 / seconds).ToString("N0") + " MB/s";
                Console.WriteLine("      耗时 " + seconds.ToString("0.00") + "s" + speed);
                Console.ResetColor();

                shaList.Add(files.Count > 1 ? sha256 + "  " + fi.Name : sha256);
            }

            Console.WriteLine();
            Console.ForegroundColor = ConsoleColor.DarkCyan;
            Console.WriteLine(line);
            Console.ResetColor();

            if (okCount > 0)
            {
                try
                {
                    Clipboard.SetText(string.Join("\r\n", shaList.ToArray()));
                    Console.ForegroundColor = ConsoleColor.Yellow;
                    Console.WriteLine(files.Count > 1
                        ? "  已把 " + okCount + " 个 SHA256 复制到剪贴板（每行：哈希  文件名）"
                        : "  SHA256 已复制到剪贴板，可直接粘贴使用");
                    Console.ResetColor();
                }
                catch
                {
                    Console.ForegroundColor = ConsoleColor.DarkYellow;
                    Console.WriteLine("  （剪贴板写入失败，请手动选中复制）");
                    Console.ResetColor();
                }
            }
            else
            {
                Console.ForegroundColor = ConsoleColor.Red;
                Console.WriteLine("  没有成功计算任何文件。");
                Console.ResetColor();
            }

            Console.WriteLine();
            Console.ForegroundColor = ConsoleColor.DarkGray;
            Console.WriteLine("  按任意键关闭窗口...");
            Console.ResetColor();
            try { Console.ReadKey(true); } catch { Thread.Sleep(3000); }
            return okCount > 0 ? 0 : 1;
        }

        private static List<string> PickFiles()
        {
            List<string> result = new List<string>();
            using (OpenFileDialog dlg = new OpenFileDialog())
            {
                dlg.Title = "选择要计算哈希的文件（可多选）";
                dlg.Multiselect = true;
                dlg.Filter = "所有文件 (*.*)|*.*";
                dlg.RestoreDirectory = true;
                if (dlg.ShowDialog() == DialogResult.OK)
                    result.AddRange(dlg.FileNames);
            }
            return result;
        }

        private static string FormatSize(long bytes)
        {
            if (bytes >= 1073741824L) return ((double)bytes / 1073741824.0).ToString("N2") + " GB";
            if (bytes >= 1048576L) return ((double)bytes / 1048576.0).ToString("N2") + " MB";
            if (bytes >= 1024L) return ((double)bytes / 1024.0).ToString("N1") + " KB";
            return bytes + " B";
        }

        private static void Compute(string path, out string md5, out string sha1, out string sha256, out string sha512, out double seconds)
        {
            using (MD5 hMd5 = MD5.Create())
            using (SHA1 hSha1 = SHA1.Create())
            using (SHA256 hSha256 = SHA256.Create())
            using (SHA512 hSha512 = SHA512.Create())
            using (FileStream fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, 1048576, FileOptions.SequentialScan))
            {
                long length = fs.Length;
                long done = 0;
                byte[] buffer = new byte[4 * 1024 * 1024];
                bool showProgress = length > 64L * 1024 * 1024;
                DateTime start = DateTime.UtcNow;
                int lastPercent = -1;
                int n;
                while ((n = fs.Read(buffer, 0, buffer.Length)) > 0)
                {
                    hMd5.TransformBlock(buffer, 0, n, null, 0);
                    hSha1.TransformBlock(buffer, 0, n, null, 0);
                    hSha256.TransformBlock(buffer, 0, n, null, 0);
                    hSha512.TransformBlock(buffer, 0, n, null, 0);
                    done += n;
                    if (showProgress && length > 0)
                    {
                        int percent = (int)(done * 100 / length);
                        if (percent != lastPercent)
                        {
                            lastPercent = percent;
                            Console.ForegroundColor = ConsoleColor.DarkGray;
                            Console.Write("\r      读取并计算 ... {0,3}%   ", percent);
                            Console.ResetColor();
                        }
                    }
                }
                if (showProgress)
                    Console.Write("\r" + new string(' ', 40) + "\r");

                byte[] empty = new byte[0];
                hMd5.TransformFinalBlock(empty, 0, 0);
                hSha1.TransformFinalBlock(empty, 0, 0);
                hSha256.TransformFinalBlock(empty, 0, 0);
                hSha512.TransformFinalBlock(empty, 0, 0);
                seconds = (DateTime.UtcNow - start).TotalSeconds;

                md5 = Hex(hMd5.Hash);
                sha1 = Hex(hSha1.Hash);
                sha256 = Hex(hSha256.Hash);
                sha512 = Hex(hSha512.Hash);
            }
        }

        private static string Hex(byte[] bytes)
        {
            StringBuilder sb = new StringBuilder(bytes.Length * 2);
            for (int i = 0; i < bytes.Length; i++)
                sb.Append(bytes[i].ToString("x2"));
            return sb.ToString();
        }
    }
}
