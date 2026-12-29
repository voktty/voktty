import babel from "@rolldown/plugin-babel";
import tailwindcss from "@tailwindcss/vite";
import react, { reactCompilerPreset } from "@vitejs/plugin-react";
import path from "node:path";
import { defineConfig, type PluginOption, type UserConfig } from "vite";

const host = process.env.TAURI_DEV_HOST;
const rootDir = import.meta.dirname;

// Shared by the desktop shell and deferred views. Group only modules already
// needed at startup so optional features stay behind their dynamic imports.
const startupModules = new Set([
  "agent-feed/lib/attentionStore.ts",
  "agent-history/lib/agentHistoryBridge.ts",
  "agent-history/store/agentHistoryStore.ts",
  "ai/lib/errors.ts",
  "ai/lib/fileAttachmentRequest.ts",
  "ai/lib/harnessCatalog.ts",
  "ai/lib/keyring.ts",
  "ai/lib/redact.ts",
  "ai/lib/security.ts",
  "ai/store/planStore.ts",
  "ai/store/snippetsStore.ts",
  "connections/model/remoteProjectRegistration.ts",
  "connections/model/remoteSshProfiles.ts",
  "editor/lib/diagnosticsStore.ts",
  "explorer/lib/path.ts",
  "harness/hooks/harnessRestoreContext.ts",
  "harness/hooks/useHarnessProjectSelection.ts",
  "harness/lib/harnessControlBridge.ts",
  "harness/lib/notchStore.ts",
  "lifecycle/windowCloseParticipants.ts",
  "lifecycle/windowSessionState.ts",
  "lsp/lib/uri.ts",
  "quick-open/lib/quickOpen.ts",
  "quick-open/lib/recentFiles.ts",
  "remote/projectFileSource.ts",
  "settings/openSettingsWindow.ts",
  "settings/settingsModalStore.ts",
  "source-control/gitHistoryRequest.ts",
  "source-control/repositoryTarget.ts",
  "ssh-native/transferBridge.ts",
  "ssh/multiplexerSelection.ts",
  "surfaces/lib/fileActionTarget.ts",
  "surfaces/lib/harnessProjectRequest.ts",
  "surfaces/lib/pathOpeningRequest.ts",
  "surfaces/lib/tabDirectoryTarget.ts",
  "surfaces/lib/tabPreviewTarget.ts",
  "tabs/lib/tabIdentity.ts",
  "tabs/lib/terminalProject.ts",
  "terminal/lib/panes.ts",
  "terminal/lib/projectTerminalRequest.ts",
  "workspace-kit/lib/memoryConversation.ts",
  "workspace-kit/lib/memoryConversations.ts",
  "workspace-kit/lib/memoryIndicatorRefresh.ts",
  "workspace-kit/lib/nativeMemoryContext.ts",
  "workspace-kit/lib/remoteMemorySource.ts",
]);

// Bundle/treemap analysis is opt-in: `ANALYZE=true pnpm build` emits stats.html.
const analyze = process.env.ANALYZE === "true";

// Module-graph inspector is opt-in via `pnpm dev:inspect`; keeps plain
// `pnpm dev` from paying its transform-tracking overhead on every run.
const inspectGraph = process.env.INSPECT === "true";

// https://vite.dev/config/
export default defineConfig(async ({ mode }): Promise<UserConfig> => ({
  plugins: [
    babel({
      presets: [reactCompilerPreset({ target: "19" })],
    }),
    react(),
    tailwindcss(),
    // Module-graph inspector at /__inspect (who-imports-what, per-plugin
    // transforms). Opt-in via `pnpm dev:inspect`, never in a production build.
    ...(mode === "development" && inspectGraph
      ? [(await import("vite-plugin-inspect")).default() as PluginOption]
      : []),
    ...(analyze
      ? [
          (await import("rollup-plugin-visualizer")).visualizer({
            filename: "stats.html",
            template: "treemap",
            gzipSize: true,
            brotliSize: true,
            open: true,
          }) as PluginOption,
        ]
      : []),
  ],
  resolve: {
    alias: {
      "@": path.resolve(rootDir, "./src"),
      // Shim keeps the ~117 kB CJS protocol package out of the bundle.
      "vscode-languageserver-protocol": path.resolve(
        rootDir,
        "./src/modules/lsp/lib/protocolShim.ts",
      ),
    },
  },
  build: {
    target:
      process.env.TAURI_ENV_PLATFORM === "windows" ? "chrome120" : "es2022",
    chunkSizeWarningLimit: 1500,
    rolldownOptions: {
      input: {
        main: path.resolve(rootDir, "index.html"),
        settings: path.resolve(rootDir, "settings.html"),
        notch: path.resolve(rootDir, "notch.html"),
        quickComposer: path.resolve(rootDir, "quick-composer.html"),
      },
      // Oxc drops `debugger` by default. These calls return undefined, so
      // marking them pure lets DCE strip them from production builds.
      treeshake: {
        manualPureFunctions: [
          "console.debug",
          "console.info",
          "console.trace",
        ],
      },
      output: {
        manualChunks(id: string) {
          // Vite's __vitePreload helper is a virtual module. Left to Rollup it
          // gets hoisted into whichever chunk it happens to land in (observed:
          // the 480kB streamdown chunk), and since every lazy importer pulls the
          // helper, that heavy chunk gets dragged into the eager startup graph.
          // Pin it to the always-eager react chunk so it costs nothing extra.
          if (id.includes("vite/preload-helper") || id.includes("/vite/dist/"))
            return "react";

          // These small shared helpers are reached by the eager workspace and
          // the deferred Harness surfaces. Keep them with the eager core so
          // splitting the Harness cannot turn one cached startup payload into
          // four extra preload requests.
          if (
            startupModules.has(id.split("/src/modules/")[1]) ||
            id.endsWith("/modules/preview/devServerStore.ts") ||
            id.endsWith("/modules/source-control/useSourceControl.ts") ||
            id.endsWith("/modules/terminal/lib/pty-bridge.ts") ||
            id.endsWith("/modules/tabs/lib/tabMetadata.ts") ||
            id.endsWith("/modules/teams/components/TeamTabChromeLazy.tsx") ||
            id.endsWith("/modules/command-palette/hooks/useSurfaceCommands.ts") ||
            id.endsWith("/modules/command-palette/lib/fuzzy.ts") ||
            id.endsWith("/styles/terminalTheme.ts")
          )
            return "core";

          // The startup shell already reaches these primitives, but Rolldown
          // emits one preload per component when they are shared by dialogs.
          // Keep their existing eager cost in one request without assigning
          // feature modules to the startup chunk.
          if (id.includes("/src/components/ui/")) return "ui";

          if (!id.includes("node_modules")) return null;

          // Ubiquitous styling utils used by `cn()` on nearly every eager
          // component. Left unassigned, Rollup absorbs them into whichever
          // feature chunk claims them first (observed: streamdown), dragging
          // that heavy chunk into the eager graph. Pin them to react (eager).
          if (
            id.includes("/clsx/") ||
            id.includes("/tailwind-merge/") ||
            id.includes("/class-variance-authority/")
          )
            return "react";

          if (id.includes("/xterm/") || id.includes("@xterm/")) return "xterm";
          // The minimap is optional and loaded only from the editor setting.
          if (id.includes("@replit/codemirror-minimap")) return "cm-minimap";
          // Lang packs and legacy modes are dynamically imported by
          // languageResolver; give each its own named chunk so they load on
          // demand instead of being glued into the codemirror core chunk.
          // (bundle audit, issue #551)
          {
            const m = id.match(/@codemirror\/lang-([\w-]+)/);
            if (m) return `cm-lang-${m[1]}`;
          }
          {
            const m = id.match(/@codemirror\/legacy-modes\/mode\/([\w-]+)/);
            if (m) return `cm-legacy-${m[1]}`;
          }
          if (id.includes("@replit/codemirror-lang-svelte"))
            return "cm-lang-svelte";
          if (
            id.includes("@codemirror/") ||
            id.includes("@uiw/codemirror") ||
            id.includes("@replit/codemirror")
          )
            return "codemirror";
          if (id.includes("/streamdown/") || id.includes("@streamdown/"))
            return "streamdown";
          if (
            id.includes("/react-dom/") ||
            id.includes("/react/") ||
            id.includes("/scheduler/")
          )
            return "react";
          // A shared icon chunk replaces dozens of startup preloads. Both
          // entries remain inside their generated startup budgets.
          if (id.includes("@hugeicons/core-free-icons")) {
            return "icons";
          }
          if (id.includes("@radix-ui/") || id.includes("/radix-ui/"))
            return "radix";

          return null;
        },
      },
    },
  },
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    host: host || "127.0.0.1",
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  test: {
    include: ["src/**/*.{test,spec}.{ts,tsx}"],
    exclude: ["**/node_modules/**", "**/PROMPTS/**", "**/src-tauri/**"],
  },
}));
