//! The dialogs' words in Simplified Chinese, by their English
//! (`denial_look::words`), as the Flutter dialog had them.

pub static CHINESE: &[(&str, &str)] = &[
    (
        "Administrator authentication required.",
        "需要管理员身份验证。",
    ),
    (
        "Authentication is required to run this command as {user}.",
        "以 {user} 身份运行此命令需要进行身份验证。",
    ),
    ("Authentication is required.", "需要进行身份验证。"),
    ("Authentication is unavailable.", "身份验证不可用。"),
    ("Authentication failed.", "身份验证失败。"),
    (
        "Authentication failed. Please try again.",
        "身份验证失败，请重试。",
    ),
    ("Too many failed attempts.", "失败次数过多。"),
    (
        "No account can authorize this action.",
        "没有可授权此操作的账户。",
    ),
    ("Password", "密码"),
    ("Authentication", "身份验证"),
    ("Enter your password", "输入密码"),
    ("Choose an account", "选择账户"),
    ("Verifying…", "正在验证…"),
    ("Preparing…", "正在准备…"),
    ("Caps Lock", "大写锁定"),
    ("Confirm", "确认"),
    ("Continue", "继续"),
    ("Close", "关闭"),
    ("Cancel", "取消"),
    ("Temporarily locked", "已暂时锁定"),
    ("Administrator", "管理员"),
    ("Allow", "允许"),
    ("Allow once", "仅允许这一次"),
    ("Always allow", "始终允许"),
    ("Decline", "拒绝"),
    ("Never allow", "始终拒绝"),
    ("Decline once", "仅拒绝这一次"),
    ("An app", "某个应用"),
    ("Open with", "打开方式"),
    ("Search apps", "搜索应用"),
    ("Always", "始终"),
    ("Just once", "仅此一次"),
    (
        "No app on this device opens this.",
        "此设备上没有可打开它的应用。",
    ),
    ("Files", "文件"),
    ("Home", "主目录"),
    ("Name", "名称"),
    ("Path", "路径"),
    ("Not found", "未找到"),
    ("Desktop", "桌面"),
    ("Documents", "文档"),
    ("Downloads", "下载"),
    ("Pictures", "图片"),
    ("Music", "音乐"),
    ("Videos", "视频"),
    ("File system", "文件系统"),
    ("{free} free of {total}", "可用 {free}，共 {total}"),
    ("Open", "打开"),
    ("Save", "保存"),
    ("Choose", "选择"),
    ("Replace", "替换"),
    ("Open file", "打开文件"),
    ("Save file", "保存文件"),
    ("Save files", "保存多个文件"),
    ("Choose a folder", "选择文件夹"),
    (
        "{name} is already here. Replace it?",
        "此处已有 {name}，要替换吗？",
    ),
    ("This folder cannot be opened.", "无法打开此文件夹。"),
    ("This folder is empty.", "此文件夹为空。"),
    ("Nothing here to show.", "此处没有可显示的项目。"),
    ("Share your screen", "共享屏幕"),
    ("Share", "共享"),
    ("Choose what the app will see.", "选择应用可以看到的内容。"),
    ("Choose what the app will see. You can pick several.", "选择应用可以看到的内容，可以多选。"),
    ("Share this again without asking", "再次共享这些内容时不再询问"),
    (
        "Share this again without asking while the app runs",
        "应用运行期间，再次共享这些内容时不再询问",
    ),
    ("There is nothing to share.", "没有可共享的内容。"),
    ("Untitled window", "无标题窗口"),
    ("Search", "搜索"),
];

#[cfg(test)]
mod tests {
    #[test]
    fn table_is_sound() {
        assert_eq!(
            denial_look::words::faults(super::CHINESE),
            Vec::<String>::new()
        );
    }
}
