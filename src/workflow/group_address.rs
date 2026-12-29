// Only a direct address at the start of a user message is a routing instruction.
// A name in a quote, a file path or the subject of a question isn't an invitation.
fn separator(c: char) -> bool {
    c.is_whitespace() || "，,、：:！!。".contains(c)
}

pub(super) fn named_members<'a>(text: &'a str, names: &[String]) -> (Vec<String>, &'a str) {
    let mut rest = text.trim_start();
    for prefix in ["请让", "麻烦", "请", "让", "叫"] {
        if let Some(tail) = rest.strip_prefix(prefix) {
            rest = tail.trim_start();
            break;
        }
    }
    let mut members = Vec::new();
    loop {
        let mut matches = names.iter().filter(|name| {
            let Some(head) = rest.get(..name.len()) else {
                return false;
            };
            let tail = &rest[name.len()..];
            !name.is_empty()
                && head.eq_ignore_ascii_case(name)
                && (tail.is_empty()
                    || tail.starts_with(separator)
                    || [
                        "请", "帮我", "你", "来", "和", "与", "一起", "讨论", "看看", "别",
                    ]
                    .iter()
                    .any(|word| tail.starts_with(word)))
        });
        let Some(name) = matches.next() else { break };
        if matches.next().is_some() {
            return (Vec::new(), text);
        }
        if !members.contains(name) {
            members.push(name.clone());
        }
        rest = rest[name.len()..].trim_start_matches(separator);
        if let Some(tail) = rest.strip_prefix(['和', '与']) {
            rest = tail.trim_start();
        }
    }
    (members, rest)
}

pub(super) fn asks_for_discussion(text: &str) -> bool {
    let mut rest = text.trim_start_matches(separator);
    for word in [
        "请",
        "让",
        "所有人",
        "大家",
        "全员",
        "各位",
        "请",
        "都",
        "一起来",
        "一起",
        "来",
        "一起",
        "开始",
        "发起",
        "一下",
        "一个",
        "一次",
    ] {
        if let Some(tail) = rest.strip_prefix(word) {
            rest = tail.trim_start_matches(separator);
        }
    }
    if rest.starts_with("讨论纪要") || rest.starts_with("讨论记录") {
        return false;
    }
    [
        "讨论",
        "聊一聊",
        "各抒己见",
        "发表意见",
        "发表一下意见",
        "发表自己的看法",
        "各自发表意见",
        "分别发表意见",
        "发表看法",
        "说说看法",
        "说说各自的看法",
        "谈谈各自的看法",
        "谈谈看法",
        "给点意见",
    ]
    .iter()
    .any(|word| rest.starts_with(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_addresses_are_bounded_and_ordered() {
        let agents = ["Annie", "Peter", "pi"].map(String::from);
        for text in ["Annie 别闲着", "请 Annie，帮我看看", "annie你看下"] {
            assert_eq!(named_members(text, &agents).0, ["Annie"]);
        }
        for text in [
            "说明 Annie 的方案",
            "picture",
            "pi.json",
            "『Annie』",
            "@Annie",
        ] {
            assert!(named_members(text, &agents).0.is_empty());
        }
        let (ids, rest) = named_members("Peter 和 Annie、Peter 一起讨论方案", &agents);
        assert_eq!(ids, ["Peter", "Annie"]);
        assert!(asks_for_discussion(rest));
        for text in [
            "所有人开始讨论一个问题",
            "大家讨论一下",
            "请大家发表意见",
            "全员，一起讨论",
        ] {
            assert!(asks_for_discussion(text));
        }
        for text in [
            "不要讨论",
            "大家不要讨论",
            "记录一下所有人开始讨论",
            "讨论纪要在哪里",
        ] {
            assert!(!asks_for_discussion(text));
        }
    }
}
