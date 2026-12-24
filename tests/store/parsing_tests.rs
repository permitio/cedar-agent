use cedar_agent::parsing::{
    check_schema, parse_policy, parse_template, MAX_POLICY_DEPTH, MAX_SCHEMA_DEPTH,
};

use crate::store::TestResult;

fn rule(condition: &str) -> String {
    format!("permit(principal, action, resource) when {{ {condition} }};")
}

#[test]
fn brackets_in_strings_and_comments_do_not_nest() -> TestResult {
    let many = "(".repeat(2 * MAX_POLICY_DEPTH);
    let conditions = [
        format!(r#"context.a == "{many}""#),
        format!(r#"context.a == "\"{many}""#),
        format!(r#"context.a == "\\" // {many}"#),
        format!("// \" {many}\ntrue"),
        format!(r#"context["// if"] == "{many}" // " {many}"#),
        "true // if ( [ {\n && context.iffy".to_owned(),
        format!(
            "[{}]== []",
            "(1), {a: 1}, [if true then 1 else 2], ".repeat(300)
        ),
    ];
    for condition in conditions {
        let text = rule(&format!("{condition}\n"));
        parse_policy("p", &text)?;
        let template = text.replace("principal,", "principal == ?principal,");
        parse_template("t", &template)?;
    }
    Ok(())
}

#[test]
fn text_after_a_string_or_comment_counts() -> TestResult {
    let deep = "(".repeat(2 * MAX_POLICY_DEPTH) + "1" + &")".repeat(2 * MAX_POLICY_DEPTH);
    let conditions = [
        format!(r#""a\\" == {deep}"#),
        format!("// comment\r{deep} == 1"),
        format!("// comment\n{deep} == 1"),
        format!("1 / 2 / {deep}"),
        format!("(] {deep}"),
        format!(
            "{}1",
            "if 1if true then 1 else ".repeat(MAX_POLICY_DEPTH / 2 + 1)
        ),
        format!("{}1", "if true, then 1 else ".repeat(MAX_POLICY_DEPTH + 1)),
    ];
    for condition in conditions {
        for error in [
            parse_policy("p", &rule(&condition)).err(),
            parse_template("p", &rule(&condition)).err(),
        ] {
            let text = error.ok_or("Expected an error")?.to_string();
            let expected = "Invalid policy `p`: nested more than 1000 levels deep at byte ";
            assert!(text.starts_with(expected), "{text}");
        }
    }
    Ok(())
}

#[test]
fn a_template_has_the_limit_of_a_policy() -> TestResult {
    let template = |terms: usize| {
        let condition = "context.a || ".repeat(terms) + "context.b";
        rule(&condition).replace("principal,", "principal == ?principal,")
    };
    parse_template("t", &template(980))?;
    let error = parse_template("t", &template(1100)).err();
    let text = error.ok_or("Expected an error")?.to_string();
    assert!(text.contains("1000 levels deep at byte"), "{text}");
    Ok(())
}

#[test]
fn a_schema_nests_in_braces_and_angle_brackets() -> TestResult {
    let sets = |levels: usize| {
        let (open, close) = ("Set<".repeat(levels), ">".repeat(levels));
        format!(
            "// {}\nentity User {{ a: {open}Long{close} }};",
            "{".repeat(100)
        )
    };
    check_schema(&sets(MAX_SCHEMA_DEPTH - 1))?;
    let error = check_schema(&sets(MAX_SCHEMA_DEPTH)).err();
    let error = error.ok_or("Expected an error")?;
    assert_eq!(error.limit, MAX_SCHEMA_DEPTH);
    assert!(sets(MAX_SCHEMA_DEPTH)[error.offset..].starts_with("<Long>"));
    let records = "{a: ".repeat(60) + "Long" + &"}".repeat(60);
    assert!(check_schema(&format!("type T = {records};")).is_err());
    Ok(())
}
