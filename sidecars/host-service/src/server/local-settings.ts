import { ServiceLayout } from "./service-layout.ts";
import { loadServiceSettings } from "./service-settings.ts";

const settings = loadServiceSettings(ServiceLayout.checkout(), process.env);
if (!settings.ok) throw new Error(settings.error.message);

/** API, OBS listener, Vite, and the dev runner share validated environment and saved overlay settings. */
export const localServerSettings = settings.value.server;

/** Private OAuth configuration is loaded once and never projected into client responses. */
export const localTwitchSettings = settings.value.twitch;

/** Owner sign-in (Device Code) configuration; null when no public Twitch client is set. */
export const localOwnerSignIn = settings.value.ownerSignIn;
