use cedar_agent::schemas::links::Link;
use cedar_agent::schemas::policies::Policy;
use cedar_agent::Store;

use crate::store::{utils::Log, TestResult};

fn template() -> Policy {
    Policy {
        id: "view".to_owned(),
        content: "permit(principal == ?principal, action, resource);".to_owned(),
    }
}

fn link(id: &str) -> Link {
    Link {
        id: id.to_owned(),
        template_id: "view".to_owned(),
        principal: Some(r#"User::"alice""#.to_owned()),
        resource: None,
    }
}

#[tokio::test]
async fn links_that_go_with_their_template_are_logged() -> TestResult {
    let (log, _recording) = Log::record();
    let store = Store::new();
    for listed in [false, true] {
        store.replace_policies(vec![template()]).await?;
        store.replace_links(vec![link("one"), link("two")]).await?;
        store.put_policy(template()).await?;
        store.replace_policies(vec![template()]).await?;
        assert_eq!(log.take()?, "");
        if listed {
            store.replace_policies(Vec::new()).await?;
        } else {
            store.delete_policy("view".to_owned()).await?;
        }
        let text = log.take()?;
        assert_eq!(text.lines().count(), 2, "{text}");
        for part in ["WARN", r#""one""#, r#""two""#, r#""view""#] {
            assert!(text.contains(part), "{text}");
        }
    }
    Ok(())
}
