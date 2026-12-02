/** Only operating-system settings cross into dev; production credentials, paths, and listeners never do. */
export function worktreeDevelopmentEnvironment(
  environment: Readonly<NodeJS.ProcessEnv>,
): NodeJS.ProcessEnv {
  const inherited = Object.fromEntries(
    [
      "PATH",
      "HOME",
      "USER",
      "TMPDIR",
      "XDG_RUNTIME_DIR",
      "XDG_CONFIG_HOME",
      "XDG_CACHE_HOME",
      "TERM",
      "NO_COLOR",
    ].flatMap((key) => {
      const value = environment[key];
      return value === undefined ? [] : [[key, value]];
    }),
  );
  return {
    ...inherited,
    NODE_ENV: "development",
    PORT: "3100",
    VITE_PORT: "5174",
    DB_PATH: "data/twitch-chat-dev.sqlite",
    TAILNET_ACCESS: "true",
    TWITCH_SETTINGS_FILE: "data/twitch-chat-dev.env",
  };
}
