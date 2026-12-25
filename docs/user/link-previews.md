# Link previews

When a message in a voice server's channel chat has a link, Invid Desktop shows a small card under the text: the site's name, the page's title, a few lines of its description and its picture. Clicking the title or the picture opens the link in your browser.

## How a preview is made

The card is made by the app of the person who sends the link, while they type it:

1. About half a second after you stop typing, your app reads the page the first link points to and makes the card. It appears above the message box.
2. When you press Enter, the card goes with your message, encrypted like the message itself. If the card isn't ready yet, the message waits up to two seconds for it, then goes without one.

Only the first link in a message gets a card. Links inside code or a spoiler never do.

If the link is a video, a track or a live channel the app can play, the card has a **Play** button, and plays it in the message. See [Play links in the chat](play-links.md).

## Privacy

- **The people reading your message never contact the linked site.** Their apps show the card your app made. The site can't see who read the message, or that anyone did. Pressing **Play** on a link is different: that opens the site's own player, so the site knows.
- **Your app does contact the site** when you type a link with previews on, as your browser would if you opened it. It sends no cookies, no account details and no "referrer", only that the request comes from "InvidDesktop link preview".
- Your app only reads public websites over HTTPS. It never reads addresses on your own network or computer, so a link can't be used to look inside your network.
- The voice server can't read the card. It stores the picture encrypted, like an image attachment.

## Sending a link without a preview

Click the **×** on the card above the message box. That link is then sent without a card until you empty the message box.

## Removing a preview later

Right-click your message and choose **Remove preview**. The message stays as it was, without its card. When you edit a message, its card shows above the message box; click its **×** to remove it as you save. Editing a message never adds a card, and removing its link removes its card.

## Turning previews off

Open **Settings → Messages** and turn off **Link previews**. Your app then doesn't read links as you type, sends links without cards, and hides the cards in other people's messages, along with **Play**.

## What servers need

Sending a card needs a voice server that supports link previews, and permission to attach files in the channel. On an older server your links go without cards. People using an older Invid Desktop see your message as usual, without the card.
