use std::sync::Arc;

use grammers_tl_types as tl;

use super::outgoing::SendBuilder;
use super::peer::{marked_channel_id, marked_id};
use super::{AnyEvent, Bot, EventCommon};

#[derive(Clone)]
pub struct ChatActionEvent {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Action {
    chat_id: i64,
    action_message: Option<tl::types::MessageService>,
    added_by: Option<AddedBy>,
    kicked_by: Option<KickedBy>,
    users: Vec<i64>,
    created: bool,
    new_title: Option<String>,
    new_photo: bool,
    photo: Option<tl::enums::Photo>,
    pin_ids: Option<Vec<i32>>,
    pin: bool,
    new_score: Option<i32>,
}

enum AddedBy {
    Itself,
    User(i64),
}

enum KickedBy {
    Itself,
    User(i64),
}

struct Inner {
    bot: Bot,
    chat_id: i64,
    action_message: Option<tl::types::MessageService>,
    user_ids: Vec<i64>,
    added_by: Option<i64>,
    kicked_by: Option<i64>,
    user_added: bool,
    user_joined: bool,
    user_left: bool,
    user_kicked: bool,
    created: bool,
    new_title: Option<String>,
    new_photo: bool,
    photo: Option<tl::enums::Photo>,
    new_pin: bool,
    pin_ids: Vec<i32>,
    unpin: bool,
    new_score: Option<i32>,
}

fn opt_peer(peer: Option<&tl::enums::Peer>) -> Option<i64> {
    peer.map(marked_id)
}

fn build(update: &tl::enums::Update) -> Option<Action> {
    use tl::enums::Update as U;
    match update {
        U::PinnedChannelMessages(u) if !u.pinned => Some(Action {
            chat_id: marked_channel_id(u.channel_id),
            pin_ids: Some(u.messages.clone()),
            pin: u.pinned,
            ..Action::default()
        }),
        U::PinnedMessages(u) if !u.pinned => Some(Action {
            chat_id: marked_id(&u.peer),
            pin_ids: Some(u.messages.clone()),
            pin: u.pinned,
            ..Action::default()
        }),
        U::ChatParticipantAdd(u) => Some(Action {
            chat_id: -u.chat_id,
            added_by: Some(if u.inviter_id != 0 {
                AddedBy::User(u.inviter_id)
            } else {
                AddedBy::Itself
            }),
            users: vec![u.user_id],
            ..Action::default()
        }),
        U::ChatParticipantDelete(u) => Some(Action {
            chat_id: -u.chat_id,
            kicked_by: Some(KickedBy::Itself),
            users: vec![u.user_id],
            ..Action::default()
        }),
        U::NewMessage(tl::types::UpdateNewMessage { message, .. })
        | U::NewChannelMessage(tl::types::UpdateNewChannelMessage { message, .. }) => {
            let tl::enums::Message::Service(msg) = message else {
                return None;
            };
            from_service(msg)
        }
        U::ChannelParticipant(u) if u.new_participant.is_some() != u.prev_participant.is_some() => {
            Some(Action {
                chat_id: marked_channel_id(u.channel_id),
                users: vec![u.user_id],
                added_by: u.new_participant.as_ref().map(|_| AddedBy::User(u.actor_id)),
                kicked_by: u.prev_participant.as_ref().map(|_| KickedBy::User(u.actor_id)),
                ..Action::default()
            })
        }
        _ => None,
    }
}

fn from_service(msg: &tl::types::MessageService) -> Option<Action> {
    use tl::enums::MessageAction as A;
    let from = opt_peer(msg.from_id.as_ref());
    let sender = from.or_else(|| match msg.peer_id {
        tl::enums::Peer::User(_) if !msg.out => Some(marked_id(&msg.peer_id)),
        _ => None,
    });
    let base = Action {
        chat_id: marked_id(&msg.peer_id),
        action_message: Some(msg.clone()),
        ..Action::default()
    };
    let from_users = || from.into_iter().collect::<Vec<_>>();
    Some(match &msg.action {
        A::ChatJoinedByLink(_) => Action {
            added_by: Some(AddedBy::Itself),
            users: from_users(),
            ..base
        },
        A::ChatAddUser(action) => {
            let added_by = if sender.is_some_and(|s| action.users == [s]) {
                Some(AddedBy::Itself)
            } else {
                from.map(AddedBy::User)
            };
            Action {
                added_by,
                users: action.users.clone(),
                ..base
            }
        }
        A::ChatDeleteUser(action) => Action {
            kicked_by: Some(match from {
                Some(id) => KickedBy::User(id),
                None => KickedBy::Itself,
            }),
            users: vec![action.user_id],
            ..base
        },
        A::ChatCreate(action) => Action {
            users: action.users.clone(),
            created: true,
            new_title: Some(action.title.clone()),
            ..base
        },
        A::ChannelCreate(action) => Action {
            created: true,
            users: from_users(),
            new_title: Some(action.title.clone()),
            ..base
        },
        A::ChatEditTitle(action) => Action {
            users: from_users(),
            new_title: Some(action.title.clone()),
            ..base
        },
        A::ChatEditPhoto(action) => Action {
            users: from_users(),
            new_photo: true,
            photo: Some(action.photo.clone()),
            ..base
        },
        A::ChatDeletePhoto => Action {
            users: from_users(),
            new_photo: true,
            ..base
        },
        A::PinMessage if msg.reply_to.is_some() => {
            let reply_id = match &msg.reply_to {
                Some(tl::enums::MessageReplyHeader::Header(h)) => h.reply_to_msg_id,
                _ => None,
            };
            Action {
                pin_ids: Some(reply_id.into_iter().collect()),
                ..base
            }
        }
        A::GameScore(action) => Action {
            new_score: Some(action.score),
            ..base
        },
        _ => return None,
    })
}

impl ChatActionEvent {
    pub(crate) fn from_update(bot: Bot, update: &tl::enums::Update) -> Option<Self> {
        let action = build(update)?;
        let (mut user_added, mut user_joined, mut user_left, mut user_kicked) = (false, false, false, false);
        let mut added_by = None;
        let mut kicked_by = None;
        match action.added_by {
            Some(AddedBy::Itself) => user_joined = true,
            Some(AddedBy::User(id)) => {
                user_added = true;
                added_by = Some(id);
            }
            None => {}
        }
        // A user "kicked by itself" left on its own.
        match action.kicked_by {
            Some(KickedBy::Itself) => user_left = true,
            Some(KickedBy::User(id)) if action.users == [id] => user_left = true,
            Some(KickedBy::User(id)) => {
                user_kicked = true;
                kicked_by = Some(id);
            }
            None => {}
        }
        let new_pin = action.pin_ids.is_some();
        Some(Self {
            inner: Arc::new(Inner {
                bot,
                chat_id: action.chat_id,
                action_message: action.action_message,
                user_ids: action.users,
                added_by,
                kicked_by,
                user_added,
                user_joined,
                user_left,
                user_kicked,
                created: action.created,
                new_title: action.new_title,
                new_photo: action.new_photo,
                photo: action.photo,
                new_pin,
                pin_ids: action.pin_ids.unwrap_or_default(),
                unpin: !action.pin,
                new_score: action.new_score,
            }),
        })
    }

    pub fn action_message(&self) -> Option<&tl::types::MessageService> {
        self.inner.action_message.as_ref()
    }

    pub fn user_id(&self) -> Option<i64> {
        self.inner.user_ids.first().copied()
    }

    pub fn user_ids(&self) -> &[i64] {
        &self.inner.user_ids
    }

    pub fn added_by(&self) -> Option<i64> {
        self.inner.added_by
    }

    pub fn kicked_by(&self) -> Option<i64> {
        self.inner.kicked_by
    }

    pub fn user_added(&self) -> bool {
        self.inner.user_added
    }

    pub fn user_joined(&self) -> bool {
        self.inner.user_joined
    }

    pub fn user_left(&self) -> bool {
        self.inner.user_left
    }

    pub fn user_kicked(&self) -> bool {
        self.inner.user_kicked
    }

    pub fn created(&self) -> bool {
        self.inner.created
    }

    pub fn new_title(&self) -> Option<&str> {
        self.inner.new_title.as_deref()
    }

    pub fn new_photo(&self) -> bool {
        self.inner.new_photo
    }

    pub fn photo(&self) -> Option<&tl::enums::Photo> {
        self.inner.photo.as_ref()
    }

    pub fn new_pin(&self) -> bool {
        self.inner.new_pin
    }

    pub fn pin_ids(&self) -> &[i32] {
        &self.inner.pin_ids
    }

    pub fn unpin(&self) -> bool {
        self.inner.unpin
    }

    pub fn new_score(&self) -> Option<i32> {
        self.inner.new_score
    }

    pub fn respond(&self, text: impl Into<String>) -> SendBuilder {
        SendBuilder::new(self.client().clone(), self.inner.chat_id, text)
    }

    pub fn reply(&self, text: impl Into<String>) -> SendBuilder {
        let reply_to = self.inner.action_message.as_ref().map(|m| m.id);
        self.respond(text).reply_to(reply_to)
    }
}

impl EventCommon for ChatActionEvent {
    fn bot(&self) -> &Bot {
        &self.inner.bot
    }

    fn sender_id(&self) -> i64 {
        self.inner
            .action_message
            .as_ref()
            .and_then(|m| opt_peer(m.from_id.as_ref()))
            .unwrap_or_default()
    }

    fn chat_id(&self) -> i64 {
        self.inner.chat_id
    }

    fn is_private(&self) -> bool {
        self.inner.chat_id > 0
    }

    fn is_group(&self) -> bool {
        self.inner.chat_id < 0 && !super::peer::is_channel_id(self.inner.chat_id)
    }

    fn is_channel(&self) -> bool {
        super::peer::is_channel_id(self.inner.chat_id)
    }

    fn to_any(&self) -> AnyEvent {
        AnyEvent::ChatAction(self.clone())
    }
}
