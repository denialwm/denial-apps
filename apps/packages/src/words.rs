//! Packages' words in Simplified Chinese, by their English
//! (`denial_look::words`).

pub static CHINESE: &[(&str, &str)] = &[
    ("Packages", "软件包"),
    ("Search packages", "搜索软件包"),
    ("The package service is not installed", "软件包服务未安装"),
    ("Packages cannot start", "软件包无法启动"),
    ("Searching", "正在搜索"),
    ("Nothing found", "未找到"),
    ("No package is called {query}", "没有名为 {query} 的软件包"),
    // Home.
    ("Updates", "更新"),
    ("Checking for updates", "正在检查更新"),
    ("Up to date", "已是最新"),
    (
        "Every package is at its newest version",
        "所有软件包均为最新版本",
    ),
    ("{count} updates", "{count} 个更新"),
    ("{size} to download", "需下载 {size}"),
    ("Update all", "全部更新"),
    ("Update {count} packages", "更新 {count} 个软件包"),
    ("Show all", "显示全部"),
    ("Show fewer", "收起"),
    ("Show more", "显示更多"),
    ("Show them", "显示"),
    ("Installed apps", "已安装的应用"),
    ("Installed packages", "已安装的软件包"),
    ("Other packages", "其他软件包"),
    ("new {version}", "新增 {version}"),
    ("removed {version}", "移除 {version}"),
    // A package.
    ("Update", "更新"),
    ("Install", "安装"),
    ("Remove", "移除"),
    ("Installed", "已安装"),
    ("Not installed", "未安装"),
    ("Install {name}", "安装 {name}"),
    ("Remove {name}", "移除 {name}"),
    ("Version", "版本"),
    ("Installed version", "已安装版本"),
    ("Package", "软件包"),
    ("Download", "下载"),
    ("Installed size", "安装大小"),
    ("License", "许可证"),
    ("Website", "网站"),
    ("Needs", "依赖"),
    ("Packager", "打包者"),
    // The change.
    ("Working out what changes", "正在计算更改"),
    ("Nothing to change", "无需更改"),
    (
        "{count} packages · {download} to download · {size} on disk",
        "{count} 个软件包 · 需下载 {download} · 磁盘 {size}",
    ),
    ("Waiting for your password", "正在等待密码"),
    ("Not signed in. Nothing changed.", "未登录，未做任何更改。"),
    (
        "The repositories changed. This is what the change does now.",
        "软件源已变化，以下是现在的更改。",
    ),
    ("Checking the repositories", "正在检查软件源"),
    ("Downloading", "正在下载"),
    ("Downloading {package}", "正在下载 {package}"),
    ("Installing {package}", "正在安装 {package}"),
    ("Removing {package}", "正在移除 {package}"),
    ("Finishing", "正在完成"),
    ("Working", "正在处理"),
    ("Done", "完成"),
    ("{current} of {total}", "第 {current} 个，共 {total} 个"),
    (
        "The change finishes even if you close Packages",
        "即使关闭软件包，更改也会完成",
    ),
    ("{count} packages changed", "已更改 {count} 个软件包"),
    ("The change failed", "更改失败"),
    ("Close", "关闭"),
    ("Cancel", "取消"),
];

#[cfg(test)]
mod tests {
    #[test]
    fn chinese_words_are_whole() {
        assert_eq!(
            denial_look::words::faults(super::CHINESE),
            Vec::<String>::new()
        );
    }
}
