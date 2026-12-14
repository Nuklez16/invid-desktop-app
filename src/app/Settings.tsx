// Settings: one dialog for Invid.au's messages and the voice server, opened
// from the account menu in either mode. Changes save as they are made.

import { useEffect, useRef, useState } from "preact/hooks";
import type { Confirm } from "../components/confirm";
import { toastError } from "../components/toast";
import { Dialog, Icon, Switch } from "../components/ui";
import { useVoice, type VoiceClient } from "../services/voice/client";
import { voiceSupported } from "../features/voice/Connections";
import { Away, Hotkeys, Security, useVoicePrefs, VoiceAudio, VoiceNotifications, VoiceSounds } from "../features/voice/VoiceSettings";
import { openAtSignIn } from "./native";
import type { Prefs } from "./prefs";

export type SettingsTab = "messages" | "audio" | "sounds" | "hotkeys" | "away" | "notifications" | "security";

const TABS: { id: SettingsTab; label: string; icon: string; voice?: true }[] = [
  { id: "messages", label: "Messages", icon: "chat_bubble" },
  { id: "audio", label: "Voice audio", icon: "mic", voice: true },
  { id: "sounds", label: "Voice sounds", icon: "music_note", voice: true },
  { id: "hotkeys", label: "Hotkeys", icon: "keyboard", voice: true },
  { id: "away", label: "Away", icon: "schedule", voice: true },
  { id: "notifications", label: "Notifications", icon: "notifications", voice: true },
  { id: "security", label: "Security", icon: "lock", voice: true },
];
// Only show audio settings on platforms with Voice.
const SHOWN = TABS.filter((tab) => voiceSupported || !tab.voice);

export function Settings({ tab: initial, prefs, onPrefs, voice, onConfirm, onClose }: {
  /** The tab to open on; a voice tab where there is no voice opens Messages. */
  tab: SettingsTab;
  prefs: Prefs;
  onPrefs: (prefs: Prefs) => void;
  voice: VoiceClient;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  const [tab, setTab] = useState<SettingsTab>(() => (SHOWN.some((item) => item.id === initial) ? initial : "messages"));
  const state = useVoice(voice);
  const voicePrefs = useVoicePrefs();
  const tabs = useRef<HTMLDivElement>(null);
  const current = SHOWN.find((item) => item.id === tab)!;

  // Arrow keys, Home and End move between tabs, as a vertical tab list does.
  function onTabKey(event: KeyboardEvent) {
    const at = SHOWN.findIndex((item) => item.id === tab);
    const next = event.key === "ArrowDown" || event.key === "ArrowRight" ? (at + 1) % SHOWN.length
      : event.key === "ArrowUp" || event.key === "ArrowLeft" ? (at - 1 + SHOWN.length) % SHOWN.length
        : event.key === "Home" ? 0
          : event.key === "End" ? SHOWN.length - 1
            : -1;
    if (next < 0) return;
    event.preventDefault();
    setTab(SHOWN[next].id);
    tabs.current?.querySelector<HTMLElement>(`#settings-tab-${SHOWN[next].id}`)?.focus();
  }

  return (
    <Dialog
      title="Settings"
      onClose={onClose}
      footer={<>
        <small class="vsettings__saved">Changes save as you make them.</small>
        <button type="button" class="button button--primary" onClick={onClose}>Done</button>
      </>}
    >
      <div class="vsettings">
        <div class="vsettings__tabs" role="tablist" aria-label="Settings sections" aria-orientation="vertical" ref={tabs} onKeyDown={onTabKey}>
          {SHOWN.map((item) => (
            <button
              type="button"
              role="tab"
              key={item.id}
              id={`settings-tab-${item.id}`}
              aria-selected={tab === item.id}
              aria-controls="settings-panel"
              tabIndex={tab === item.id ? 0 : -1}
              data-autofocus={tab === item.id || undefined}
              class={`vsettings__tab${tab === item.id ? " is-active" : ""}`}
              onClick={() => setTab(item.id)}
            >
              <Icon name={item.icon} size={18} />{item.label}
            </button>
          ))}
        </div>
        <div class="vsettings__panel voice-form" role="tabpanel" id="settings-panel" aria-labelledby={`settings-tab-${tab}`}>
          <h3 class="vsettings__title">{current.label}</h3>
          {tab === "messages" && <MessageSettings prefs={prefs} onPrefs={onPrefs} />}
          {tab === "audio" && <VoiceAudio voice={voice} {...voicePrefs} onHotkeys={() => {
            // The button that asked unmounts with the Audio tab; focus goes to the tab it opens.
            setTab("hotkeys");
            tabs.current?.querySelector<HTMLElement>("#settings-tab-hotkeys")?.focus();
          }} />}
          {tab === "sounds" && <VoiceSounds {...voicePrefs} />}
          {tab === "hotkeys" && <Hotkeys {...voicePrefs} failed={state.hotkeysFailed} note={state.hotkeysNote} triggers={state.hotkeysTriggers} connected={state.phase === "connected"} />}
          {tab === "away" && <Away {...voicePrefs} />}
          {tab === "notifications" && <VoiceNotifications server={state.phase !== "idle" ? state.server : undefined} />}
          {tab === "security" && <Security voice={voice} state={state} onConfirm={onConfirm} />}
        </div>
      </div>
    </Dialog>
  );
}

/** Invid.au's messages: sounds, desktop notifications and the taskbar. Mute is also in the tray menu. */
function MessageSettings({ prefs, onPrefs }: { prefs: Prefs; onPrefs: (prefs: Prefs) => void }) {
  const [atSignIn, setAtSignIn] = useState(false);
  useEffect(() => {
    if (openAtSignIn.available) void openAtSignIn.get().then(setAtSignIn, () => undefined);
  }, []);
  return (
    <>
      <fieldset class="vsettings__group">
        <legend>Notifications</legend>
        <Switch
          label="Mute all notifications"
          hint="Silences sounds, desktop notifications and taskbar flashes. Also in the tray menu."
          checked={prefs.muted}
          onChange={(muted) => onPrefs({ ...prefs, muted })}
        />
      </fieldset>
      <fieldset class="vsettings__group">
        <legend>Sounds</legend>
        <Switch
          label="Message sounds"
          hint="Play a sound when a message arrives"
          checked={prefs.sound}
          onChange={(sound) => onPrefs({ ...prefs, sound })}
        />
        <Switch
          label="Play while Invid Desktop is in front"
          hint="Off means sounds only play when you are in another window"
          checked={prefs.soundFocused}
          onChange={(soundFocused) => onPrefs({ ...prefs, soundFocused })}
        />
      </fieldset>
      <fieldset class="vsettings__group">
        <legend>Typing</legend>
        <Switch
          label="Check spelling"
          hint="Underlines misspelt words in Australian English, in direct messages and channels. Right-click one for suggestions."
          checked={prefs.spellcheck}
          onChange={(spellcheck) => onPrefs({ ...prefs, spellcheck })}
        />
      </fieldset>
      {openAtSignIn.available && (
        <fieldset class="vsettings__group">
          <legend>Desktop</legend>
          <Switch
            label="Desktop notifications"
            hint="Show who wrote and what they said when Invid Desktop is not in front"
            checked={prefs.desktop}
            onChange={(desktop) => onPrefs({ ...prefs, desktop })}
          />
          <Switch
            label="Flash the taskbar button"
            hint="Until you come back to the window"
            checked={prefs.flash}
            onChange={(flash) => onPrefs({ ...prefs, flash })}
          />
          <Switch
            label="Open Invid Desktop when I sign in to my computer"
            hint="Starts in the tray so you don't miss messages"
            checked={atSignIn}
            onChange={(on) => {
              setAtSignIn(on);
              openAtSignIn.set(on).catch((failure) => {
                setAtSignIn(!on);
                toastError("Couldn't change the start-up setting", failure);
              });
            }}
          />
        </fieldset>
      )}
    </>
  );
}
