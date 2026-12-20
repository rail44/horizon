//! A prompt's content blocks as the message the model is sent: its text, the
//! files it links to, and those it embeds.

use agent_client_protocol::v2::schema as v2;

use super::rpc::RpcError;
use crate::parts::Take;

/// A prompt read: the message it makes, and the person's own words.
#[derive(Debug)]
pub(super) struct Prompt {
    /// The message's text blocks, in the prompt's order.
    pub(super) content: Vec<String>,
    /// The person's own text, without what the files it names add.
    pub(super) text: String,
    /// The blocks as they were sent, where some are not text: what the
    /// client is told the message is, again.
    pub(super) sent: Option<serde_json::Value>,
}

/// The id of the message a prompt sent to session `session` under `key`
/// makes: the same one each time the prompt is sent again.
pub(super) fn keyed_id(session: &str, key: &str) -> String {
    let of_session = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, session.as_bytes());
    let id = uuid::Uuid::new_v5(&of_session, key.as_bytes());
    format!("msg_{}", id.simple())
}

/// `blocks` as a prompt, the agent's parts taking `takes`; or why this
/// agent does not take one of them.
pub(super) fn read(takes: &[Take], blocks: &[v2::ContentBlock]) -> Result<Prompt, RpcError> {
    let mut prompt = Prompt {
        content: Vec::new(),
        text: String::new(),
        sent: None,
    };
    for block in blocks {
        match block {
            v2::ContentBlock::Text(text) => {
                prompt.content.push(text.text.clone());
                prompt.text.push_str(&text.text);
            }
            v2::ContentBlock::ResourceLink(link) => prompt.content.push(linked(link)),
            v2::ContentBlock::Resource(resource) if takes.contains(&Take::Files) => {
                prompt.content.push(embedded(&resource.resource)?);
            }
            v2::ContentBlock::Resource(_) => return Err(not_taken("embeddedContext")),
            v2::ContentBlock::Image(_) => return Err(not_taken("image")),
            v2::ContentBlock::Audio(_) => return Err(not_taken("audio")),
            _ => {
                return Err(RpcError::invalid_params(
                    "this agent does not take a prompt with a content type it does not know",
                ));
            }
        }
    }
    if blocks
        .iter()
        .any(|block| !matches!(block, v2::ContentBlock::Text(_)))
    {
        prompt.sent = serde_json::to_value(blocks).ok();
    }
    Ok(prompt)
}

/// The operation a message's note of the blocks it was sent in is under,
/// and the note's key.
pub(super) const NAME: &str = "prompt";
pub(super) const SENT: &str = "sent";

/// What a linked file says: its name and where it is.
fn linked(link: &v2::ResourceLink) -> String {
    let name = link.title.as_deref().unwrap_or(&link.name);
    format!("The prompt links to the file {name} at {}.", link.uri)
}

/// What an embedded file says: where it is and what it holds.
fn embedded(resource: &v2::EmbeddedResourceResource) -> Result<String, RpcError> {
    match resource {
        v2::EmbeddedResourceResource::TextResourceContents(contents) => Ok(format!(
            "The prompt embeds the file at {}:\n\n{}",
            contents.uri, contents.text
        )),
        v2::EmbeddedResourceResource::BlobResourceContents(contents) => {
            Err(RpcError::invalid_params(format!(
                "this agent takes a text resource in a prompt only, not a blob ({})",
                contents.uri
            )))
        }
        _ => Err(RpcError::invalid_params(
            "this agent takes a text resource in a prompt only",
        )),
    }
}

/// Why a prompt with a block of the kind `kind` is refused: the capability it
/// needs is not one this agent advertises.
fn not_taken(kind: &str) -> RpcError {
    RpcError::invalid_params(format!(
        "this agent does not take {kind} content in a prompt: it does not advertise the `{kind}` prompt capability"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> v2::ContentBlock {
        v2::ContentBlock::Text(v2::TextContent::new(text))
    }

    fn link(name: &str, uri: &str) -> v2::ContentBlock {
        v2::ContentBlock::ResourceLink(v2::ResourceLink::new(name, uri))
    }

    fn resource(uri: &str, text: &str) -> v2::ContentBlock {
        v2::ContentBlock::Resource(v2::EmbeddedResource::new(
            v2::EmbeddedResourceResource::TextResourceContents(v2::TextResourceContents::new(
                text, uri,
            )),
        ))
    }

    #[test]
    fn a_linked_file_gives_its_location_and_an_embedded_one_its_text() {
        let prompt = read(
            &[Take::Files],
            &[
                text("look at "),
                link("plan.md", "file:///w/plan.md"),
                resource("file:///w/notes.txt", "NOTE-TEXT"),
            ],
        )
        .unwrap();
        assert_eq!(prompt.text, "look at ");
        // What was sent is kept as it was sent, for the client.
        let sent: Vec<v2::ContentBlock> =
            serde_json::from_value(prompt.sent.clone().unwrap()).unwrap();
        assert!(matches!(sent[1], v2::ContentBlock::ResourceLink(_)));
        assert!(matches!(sent[2], v2::ContentBlock::Resource(_)));
        assert!(
            read(&[Take::Files], &[text("only text")])
                .unwrap()
                .sent
                .is_none()
        );
        assert_eq!(prompt.content.len(), 3);
        assert_eq!(prompt.content[0], "look at ");
        assert!(
            prompt.content[1].contains("plan.md"),
            "{:?}",
            prompt.content
        );
        assert!(
            prompt.content[1].contains("file:///w/plan.md"),
            "{:?}",
            prompt.content
        );
        assert!(
            prompt.content[2].contains("file:///w/notes.txt"),
            "{:?}",
            prompt.content
        );
        assert!(
            prompt.content[2].contains("NOTE-TEXT"),
            "{:?}",
            prompt.content
        );
    }

    #[test]
    fn a_block_of_a_type_this_agent_does_not_know_refuses_the_prompt() {
        let unknown: v2::ContentBlock =
            serde_json::from_value(serde_json::json!({ "type": "hologram", "data": "" })).unwrap();
        let refused = read(&[Take::Files], &[text("see this"), unknown]).unwrap_err();
        assert_eq!(refused.code, -32602);
    }

    #[test]
    fn a_key_names_one_message_in_one_session() {
        let id = keyed_id("s1", "k1");
        assert!(id.starts_with("msg_"), "{id}");
        assert_eq!(id, keyed_id("s1", "k1"));
        assert_ne!(id, keyed_id("s1", "k2"));
        assert_ne!(id, keyed_id("s2", "k1"));
    }

    #[test]
    fn a_link_is_named_by_its_title_when_it_has_one() {
        let mut link = v2::ResourceLink::new("plan.md", "file:///w/plan.md");
        link.title = Some("The plan".to_string());
        let prompt = read(&[], &[v2::ContentBlock::ResourceLink(link)]).unwrap();
        assert!(
            prompt.content[0].contains("The plan"),
            "{:?}",
            prompt.content
        );
    }

    #[test]
    fn what_this_agent_does_not_take_is_refused_by_kind() {
        let refused = |block: v2::ContentBlock| read(&[Take::Files], &[block]).unwrap_err().message;
        let image = v2::ContentBlock::Image(v2::ImageContent::new("AAAA", "image/png"));
        assert!(refused(image).contains("image"));
        let audio = v2::ContentBlock::Audio(v2::AudioContent::new("AAAA", "audio/wav"));
        assert!(refused(audio).contains("audio"));
        let blob = v2::ContentBlock::Resource(v2::EmbeddedResource::new(
            v2::EmbeddedResourceResource::BlobResourceContents(v2::BlobResourceContents::new(
                "AAAA",
                "file:///w/a.bin",
            )),
        ));
        let why = refused(blob);
        assert!(why.contains("blob"), "{why}");
        assert!(why.contains("file:///w/a.bin"), "{why}");
    }
}
