# Next release: draft notes

Drafts, gathered while features land. Each block is one feature's lines.

## Link previews in channel chat

- A message with a link shows a card under its text in channel chat: the site, the page's title, a few lines of description and its picture. Click the title or picture to open the link.
- The sender's app makes the card while they type, and it goes encrypted with the message: people reading it never contact the linked site.
- The card shows above the message box before you send; × sends the link without it. Right-click your message and choose Remove preview to take it away later.
- Settings → Messages → Link previews turns them off: nothing is fetched or sent, and other people's cards are hidden.
- Needs a voice server with link previews (`link.preview`); on older servers links go without cards.
