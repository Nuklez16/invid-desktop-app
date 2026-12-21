# Optional voice server abilities are listed in `features`, and the protocol number stays 1

*Superseded in part: protocol 2 is now required ([ADR 0008](0008-native-communications.md)); optional abilities are still listed in `features` by the rule below.*

Categories, channel descriptions and user limits needed new fields and operations on the voice server. The app checks the protocol number for an exact match, so raising it would lock every installed app out of an updated server, and every updated app out of a server not yet updated. People update apps and servers on their own schedules, and the servers belong to third parties. We decided the number stays 1 and a server names what it can do beyond that in a `features` list, in `/api/info` and in `hello` (`categories`, `channel.description`, `channel.limit`). The app shows what the connected server lists and hides the rest (`hasFeature`). A server from before the list has none, which means none of them.

*Added since, by the same rule and with the protocol number still 1: `members.list` (the Members panel, first called the User List) and `category.image` (a category's custom icon).*

## Considered Options

- **Raise the protocol number.** Rejected: with an exact match, 0.4.0 apps and updated servers would refuse each other.
- **Relax the check to "the server's number is at least ours".** Rejected: it says nothing about which of several independent abilities a server has, and it would let a breaking change through as quietly as an additive one.
- **Probe by trying the operation and watching it fail.** Rejected: the person would meet errors where a hidden control would do.

## Consequences

- Every screen that depends on a feature must check for it. A server without `categories` shows no categories and no Category field, one without `channel.limit` shows no User limit, one without `members.list` has no Members panel, and one without `category.image` shows only the category's icon.
- The voice server must go on ignoring fields and events it does not know, as an older app sends none of the new ones and a newer app may send more than an older server knows. The protocol document (`docs/protocol.md` in the voice server) is where a new feature is named.
- A change that cannot be made additive still needs a new protocol number, and the lock-out that comes with it.
