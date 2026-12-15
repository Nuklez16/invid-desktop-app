// Why protocol 2's live connection never opened, from the engine's reason.

import { VoiceError } from "./types.ts";

/**
 * Why the live connection never opened, in words for the person connecting.
 * The sign-in before it worked over TCP, so no answer at all means UDP.
 */
export function openFailure(reason: string | null, port: number): VoiceError {
  switch (reason) {
    case "unreachable":
      return new VoiceError("udp_unreachable", `The server answered, but not over UDP. Invid needs both TCP and UDP on port ${port}: ask the server's owner to forward UDP ${port} as well and allow it through their firewall. If you're on a network that blocks UDP (some workplaces, schools or VPNs), try another network.`);
    case "certificate":
      return new VoiceError("identity", "The server's voice connection used a different certificate from the one you confirmed. It was not contacted further. Ask its owner whether they changed the server's certificate.");
    case "incompatible":
      return new VoiceError("protocol", "The server's voice connection doesn't match this version of Invid Desktop. Ask its owner to update the server.");
    case "refused":
      return new VoiceError("unreachable", "The server turned down the voice connection. Try again; if it keeps happening, ask its owner to check the server's log.");
    default:
      return new VoiceError("unreachable", "The server closed the connection.");
  }
}

/**
 * Whether a saved server may answer with a different server ID. Only when the
 * person has just trusted a certificate other than the saved one: a rebuilt
 * server has both a new certificate and a new ID. Without that say-so a
 * changed ID is refused, as is one that another saved server holds (checked
 * by the caller).
 */
export function identityChange(
  saved: { pin?: string; serverId?: string } | undefined,
  asked: { pin?: string; serverId?: string },
  presented: string,
): "same" | "rebuilt" | "refused" {
  const expected = saved?.serverId ?? asked.serverId;
  if (!expected || expected === presented) return "same";
  return saved?.pin && asked.pin && asked.pin !== saved.pin ? "rebuilt" : "refused";
}
