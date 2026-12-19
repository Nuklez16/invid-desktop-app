// A Socket.IO 4 server speaking the website's direct-message events, for
// inbox/live.rs's `speaks_socket_io_with_the_real_server` test:
//   node live_socket.mjs <directory holding node_modules/socket.io>
// Prints "port N", then a line for each event it receives.
import { createRequire } from "node:module";
import { createServer } from "node:http";

const require = createRequire(`${process.argv[2]}/`);
const { Server } = require("socket.io");
const http = createServer();
// A short heartbeat, so a client that never answers pings is dropped.
const io = new Server(http, { transports: ["websocket"], pingInterval: 300, pingTimeout: 200 });
// "good" signs in; "guest" is a token the website no longer accepts, which
// it lets connect as a guest; anything else is refused.
const tokens = ["good", "guest"];
io.use((socket, next) => (tokens.includes(socket.handshake.auth.token) ? next() : next(new Error("refused"))));
io.on("connection", socket => {
  // The website pushes the inbox to a signed-in socket as it connects.
  if (socket.handshake.auth.token === "good") {
    setTimeout(() => socket.emit("inbox:update", { count: 0, recent: [] }), 50);
  }
  socket.on("dm:join", (payload, ack) => {
    console.log(`join ${JSON.stringify(payload)}`);
    socket.join(`dm:${payload.conversationId}`);
    ack({ ok: true });
    socket.emit("dm:typing", { conversationId: payload.conversationId, typingUsers: ["Me", "ana"] });
  });
  socket.on("dm:viewing", payload => console.log(`viewing ${JSON.stringify(payload)}`));
  socket.on("dm:typing", ({ conversationId }) => {
    console.log(`typing ${conversationId}`);
    socket.emit("dm:message", { conversationId, id: 5, message: "hi" });
  });
  socket.on("dm:stop_typing", ({ conversationId }) => console.log(`stop ${conversationId}`));
  socket.on("dm:leave", ({ conversationId }) => {
    console.log(`leave ${conversationId}`);
    // What the website sends when a token, session or membership ends.
    socket.emit("dm:rooms:lost", { conversationIds: [conversationId] });
  });
});
http.listen(0, "127.0.0.1", () => console.log(`port ${http.address().port}`));
