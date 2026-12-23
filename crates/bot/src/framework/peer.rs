use grammers_client::peer::Peer;
use grammers_tl_types as tl;
use pgb_telegram::UserInfo;

const MARKED_CHANNEL_OFFSET: i64 = 1_000_000_000_000;

pub fn marked_id(peer: &tl::enums::Peer) -> i64 {
    match peer {
        tl::enums::Peer::User(p) => p.user_id,
        tl::enums::Peer::Chat(p) => -p.chat_id,
        tl::enums::Peer::Channel(p) => -(MARKED_CHANNEL_OFFSET + p.channel_id),
    }
}

pub fn marked_channel_id(channel_id: i64) -> i64 {
    -(MARKED_CHANNEL_OFFSET + channel_id)
}

pub fn is_channel_id(marked: i64) -> bool {
    marked < -MARKED_CHANNEL_OFFSET
}

pub fn user_info(user: &tl::enums::User) -> Option<UserInfo> {
    match user {
        tl::enums::User::User(u) => Some(UserInfo {
            id: u.id,
            first_name: u.first_name.clone(),
            last_name: u.last_name.clone(),
            username: u.username.clone(),
            bot: u.bot,
            deleted: u.deleted,
        }),
        tl::enums::User::Empty(_) => None,
    }
}

pub fn peer_user_info(peer: Option<&Peer>) -> Option<UserInfo> {
    match peer? {
        Peer::User(user) => user_info(&user.raw),
        _ => None,
    }
}

pub fn peer_is_group(peer: Option<&Peer>) -> Option<bool> {
    match peer? {
        Peer::Group(_) => Some(true),
        Peer::Channel(_) => Some(false),
        _ => None,
    }
}
