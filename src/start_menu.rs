//! The names of the programs in the start menu, so that a model that only hears the user can say which of them to open.
use anyhow::{Context, Result};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
use windows::core::PWSTR;

/// A question with choices takes 255 of them at most, and one of them is "none".
pub const MOST: usize = 254;

/// A narrow, offline fast path for one explicit open/switch request. Returns the installed display
/// name, never a command, path, URL, inferred alias or partial name. Unclear requests stay with the
/// ordinary agent. ASCII case and spacing are insignificant; duplicate matching labels are ambiguous.
pub fn requested_program(words: &str, programs: &[String]) -> Option<String> {
    fn invisible_or_control(text: &str) -> bool {
        text.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
    }
    fn normalized(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
    }
    if words.len() > 1024 || invisible_or_control(words) { return None; }
    let clean = normalized(words);
    let mut request = clean.as_str();
    if let Some(last) = request.chars().last().filter(|c| matches!(c, '.' | '。' | '!' | '！')) {
        request = request[..request.len() - last.len_utf8()].trim_end();
    }
    let target = [
        "请帮我打开一下", "帮我打开一下", "请打开一下", "打开一下",
        "请帮我打开", "帮我打开", "请打开", "打开",
        "请帮我切换到", "帮我切换到", "请切换到", "切换到", "请切到", "切到",
        "please switch to ", "switch to ", "please open ", "open ",
    ].into_iter().find_map(|prefix| request.strip_prefix(prefix))?.trim();
    if target.is_empty() || target.chars().count() > 128 { return None; }
    // Permit conservative display-name characters only. Dots, URI/drive separators, quotes,
    // shell metacharacters, options and internal sentence punctuation all fail closed.
    if !target.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '(' | ')' | '（' | '）'))
        || target.split(' ').any(|part| part.starts_with('-'))
        || target.starts_with("http") || target.starts_with("www") { return None; }
    let mut brackets = vec![];
    for c in target.chars() {
        match c {
            '(' => brackets.push(')'), '（' => brackets.push('）'),
            ')' | '）' if brackets.pop() != Some(c) => return None,
            _ => {}
        }
    }
    if !brackets.is_empty() { return None; }
    if ["然后", "接着", "顺便", "同时", "之后", "之前", "如果", "假如", "不要", "先别", "别打开", "打开", "切换", "关闭", "运行", "执行", "输入", "点击", "发送", "发消息", "发邮件", "发给", "帮我", "给我", "复制", "粘贴", "移动", "重命名", "删除", "搜索", "查找", "安装", "下载", "网页", "网站", "官网", "网址", "链接", "路径", "文件夹"]
        .iter().any(|word| target.contains(word))
        || target.char_indices().any(|(at, c)| at > 0 && matches!(c, '和' | '与' | '及' | '或' | '并'))
        || target.split(' ').any(|word| matches!(word, "and" | "then" | "or" | "also" | "after" | "before" | "while" | "but" | "unless" | "if" | "not" | "dont" | "instead" | "except" | "via" | "with" | "using" | "run" | "execute" | "open" | "switch" | "close" | "start" | "send" | "type" | "click" | "delete" | "search" | "find" | "install" | "download" | "paste" | "copy" | "write" | "move" | "rename")) { return None; }
    let mut found = None;
    for program in programs {
        if normalized(program) == target {
            if found.is_some() || invisible_or_control(program) { return None; }
            found = Some(program.clone());
        }
    }
    found
}

/// Read once at the start. It takes a few milliseconds up to a second, depending on how much is installed.
pub fn programs() -> Result<Vec<String>> {
    Ok(only_programs(menu()?))
}

/// Never collapse ambiguous names into a single match in the local shortcut.
pub fn local_programs() -> Result<Vec<String>> {
    Ok(filtered(menu()?))
}

fn menu() -> Result<Vec<(String, String)>> {
    // the shell wants a thread of its own kind, and ours are of another one
    let all = std::thread::spawn(|| unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let all = entries();
        CoUninitialize();
        all
    });
    all.join().ok().context("读取开始菜单失败")?
}

/// Everything in the start menu: what it is called, and what it stands for.
unsafe fn entries() -> Result<Vec<(String, String)>> {
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let list: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let (mut out, mut next) = (vec![], [None]);
        // at the end it says "false", which is no error, and gives nothing
        while list.Next(&mut next, None).is_ok() {
            let Some(item) = next[0].take() else { break };
            out.push((name(&item, SIGDN_NORMALDISPLAY)?, name(&item, SIGDN_PARENTRELATIVEPARSING).unwrap_or_default()));
        }
        Ok(out)
    }
}

unsafe fn name(item: &IShellItem, kind: SIGDN) -> Result<String> {
    unsafe {
        let p: PWSTR = item.GetDisplayName(kind)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as _));
        Ok(s?)
    }
}

/// Without what nobody asks for by voice: web pages, papers, and what removes a program. Each name once, for one has to be enough to find it.
fn only_programs(all: Vec<(String, String)>) -> Vec<String> {
    let mut names = std::collections::HashSet::new();
    filtered(all).into_iter().filter(|n| names.insert(n.to_ascii_lowercase())).take(MOST).collect()
}

fn filtered(all: Vec<(String, String)>) -> Vec<String> {
    const PAPERS: [&str; 9] = [".html", ".htm", ".pdf", ".txt", ".chm", ".url", ".rtf", ".md", ".hlp"];
    const WORDS: [&str; 11] = ["uninstall", "卸载", "documentation", " docs", "manual", "readme", "release notes", "faq", " website", "用户手册", "帮助文档"];
    let mut out: Vec<String> = vec![];
    for (name, what) in all {
        let (name, n, w) = (name.trim(), name.to_lowercase(), what.to_lowercase());
        let program = !w.starts_with("http") && !PAPERS.iter().any(|p| w.ends_with(p)) && !w.contains("unins") && !WORDS.iter().any(|p| n.contains(p));
        if program && !name.is_empty() {
            out.push(name.into());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(names: &[&str]) -> Vec<String> { names.iter().map(|name| (*name).into()).collect() }

    #[test]
    fn requested_program_treats_arbitrary_names_the_same_and_preserves_ambiguity() {
        for i in 0..128 {
            let token = (i as u32).wrapping_mul(2_654_435_761);
            let name = match i % 4 {
                0 => format!("LabTool {token:08x}测试"),
                1 => format!("试验台-{token}"),
                2 => format!("Éditeur_{token} (Preview)"),
                _ => format!("環境設定 {token}"),
            };
            let entry = (name.clone(), format!("test-app-{i}"));
            let phrase = format!("打开 {name}");
            assert_eq!(requested_program(&phrase, &filtered(vec![entry.clone()])), Some(name.clone()));
            assert_eq!(requested_program(&phrase, &filtered(vec![entry, (name, "another".into())])), None);
        }
    }

    #[test]
    fn requested_program_accepts_only_explicit_complete_installed_names() {
        let programs = installed(&["Atlas", "记事本", "微信", "Google Chrome", "Visual Studio Code", "Windows Terminal (Preview)", "和平精英"]);
        for (words, expected) in [
            ("打开atlas", "Atlas"), ("  请帮我打开 Atlas。 ", "Atlas"), ("帮我打开一下记事本", "记事本"),
            ("切换到 微信", "微信"), ("请切到微信！", "微信"), ("OPEN Atlas.", "Atlas"),
            ("please open Google   Chrome", "Google Chrome"), ("SWITCH TO Visual Studio Code", "Visual Studio Code"),
            ("please switch to Windows Terminal (Preview)", "Windows Terminal (Preview)"), ("打开和平精英", "和平精英"),
        ] { assert_eq!(requested_program(words, &programs).as_deref(), Some(expected), "{words}"); }
    }

    #[test]
    fn requested_program_uses_whole_names_and_rejects_aliases_or_ambiguous_labels() {
        assert_eq!(requested_program("open Google Chrome", &installed(&["Chrome", "Google Chrome"])), Some("Google Chrome".into()));
        for (words, programs) in [
            ("打开Atlas", installed(&["Atlas Studio"])), ("打开记事本", installed(&["Notepad"])),
            ("open Code", installed(&["Visual Studio Code"])), ("打开微信", vec![]),
            ("open Atlas", installed(&["Atlas", "atlas"])), ("打开 Atlas", installed(&["Atlas", " Atlas "])),
            ("open Google Chrome", installed(&["Google Chrome", "Google   Chrome"])),
        ] { assert_eq!(requested_program(words, &programs), None, "{words}"); }
    }

    #[test]
    fn requested_program_rejects_paths_websites_commands_and_combined_intents() {
        // Even a similarly named installed entry cannot turn compound speech into a one-app command.
        let requests = [
            "打开Atlas和微信", "打开Atlas并打开微信", "打开Atlas然后发消息", "打开Atlas，找到张三", "打开Atlas。再打开记事本",
            "打开Atlas或微信", "打开微信以及记事本", "打开Atlas再发消息", "打开Atlas帮我复制内容", "先别打开Atlas", "不要打开Atlas", "你能打开Atlas吗", "打开Atlas？",
            "open Atlas and WeChat", "switch to Atlas then send a message", "open Atlas or Notepad", "open Atlas with arguments", "open Atlas send a message", "open Atlas close it",
            "open https://example.com", "打开www.example.com", "打开Atlas官网", "打开网页", "open file:///C:/Atlas.exe",
            "打开C:\\Atlas.exe", "open ../Atlas", "open Atlas.exe", "open Atlas --debug", "open Atlas -flag", "open Atlas; calc",
            "open Atlas && calc", "open $(calc)", "open `calc`", "open Atlas | calc", "open Atlas\n", "open\tAtlas", "open Atlas\u{2028}",
        ];
        for words in requests {
            let stripped = words.strip_prefix("打开").or_else(|| words.strip_prefix("open ")).or_else(|| words.strip_prefix("switch to ")).unwrap_or(words);
            let programs = installed(&["Atlas", "微信", "记事本", stripped]);
            assert_eq!(requested_program(words, &programs), None, "{words}");
        }
    }

    #[test]
    fn requested_program_rejects_fragments_invisible_text_and_excessive_input() {
        let programs = installed(&["Atlas", "微信", "Atlas (Preview)"]);
        for words in ["", "Atlas", "打开", "请打开", "open", "switch to", "openAtlas", "打开At", "打开Ａｔｌａｓ", "打开Atlas\u{200b}", "open Atlas (Preview", "open Atlas (Preview))", "打开Atlas！！"] {
            assert_eq!(requested_program(words, &programs), None, "{words}");
        }
        assert_eq!(requested_program(&format!("打开{}", "Q".repeat(1025)), &programs), None);
        assert_eq!(requested_program("open Atlas", &installed(&["Atlas", "Atlas\u{200b}"])), Some("Atlas".into()));
    }

    #[test]
    fn papers_and_uninstallers_are_no_programs() {
        let e = |n: &str, w: &str| (n.to_string(), w.to_string());
        let all = vec![
            e("记事本", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"), e("Google Chrome", "Chrome"), e("ChatGPT", "a"), e("ChatGPT ", "b"), e("Counter-Strike 2", "steam://rungameid/730"),
            e("获取帮助", "Microsoft.GetHelp_8wekyb3d8bbwe!App"), e("Node.js website", "https://nodejs.org/"), e("ReadMe", "{7C5A40EF}\\Afterburner\\Doc\\ReadMe.pdf"),
            e("卸载某输入法", "x"), e("三角洲行动", "{6D8}\\launcher.exe"), e("Uninstall Telegram", "unins000.exe"), e("用户手册 (PDF, English)", "a.pdf"),
        ];
        assert_eq!(only_programs(all), ["记事本", "Google Chrome", "ChatGPT", "Counter-Strike 2", "获取帮助", "三角洲行动"]);
        assert_eq!(only_programs((0..400).map(|i| e(&format!("程序 {i}"), "x")).collect()).len(), MOST);
    }

    #[test]
    fn this_pc_has_some() {
        let all = programs().unwrap();
        // how many, not which ones: that is nobody's business
        println!("{} programs", all.len());
        assert!(!all.is_empty() && all.len() <= MOST);
    }
}
