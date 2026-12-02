import { startLocalService } from "./local-service";
import { localOwnerSignIn, localServerSettings, localTwitchSettings } from "./local-settings";
import { ServiceLayout } from "./service-layout";

await startLocalService(
  ServiceLayout.checkout(),
  {
    server: localServerSettings,
    twitch: localTwitchSettings,
    ownerSignIn: localOwnerSignIn,
  },
  { kind: "checkout" },
);
