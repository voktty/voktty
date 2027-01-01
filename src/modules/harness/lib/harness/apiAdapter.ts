import { retireApiMemoryTargets } from "@/modules/harness/lib/apiMemoryTarget";
import { assertHarnessMemoryTarget } from "@/modules/harness/lib/harnessMemoryDelivery";
import { assertAiProjectKitMemoryTarget, type PreparedAiMemoryInput } from "@/modules/ai/lib/projectKitMemory";
import { createProxyFetch } from "@/modules/ai/lib/proxyFetch";
import { getAllKeys, getCustomEndpointKey } from "@/modules/ai/lib/keyring";
import {
  getProvider,
  isCompatModelId,
  MODEL_CONTEXT_LIMITS,
  MODELS,
  parseCompatModelId,
  providerNeedsKey,
  type CustomEndpoint,
  type ProviderId,
} from "@/modules/ai/config";
import { usePreferencesStore } from "@/modules/settings/preferences";
import { onKeysChanged } from "@/modules/settings/store";
import { t } from "@/modules/i18n";
import { isRemoteProjectPath } from "@/modules/harness/lib/recents";
import {
  API_PROVIDER_MODEL_PREFIX,
  syncCustomEndpointsToHarness,
  syncKeyedProvidersToHarness,
} from "../models";
import { registerHarness, type HarnessAdapter } from "./registry";
import { HarnessSteerRejectedError } from "./types";
import type {
  ApprovalDecision,
  SendTurnInput,
  SteerTurnInput,
} from "./types";
import type { LanguageModel, ModelMessage } from "ai";

const localProxyFetch = createProxyFetch({ allowPrivateNetwork: true });

const activeControllers = new Map<string, AbortController>();
type ApiTarget = Pick<SendTurnInput, "cwd" | "model" | "providerAccountId">;
type SessionSettings = Pick<SendTurnInput, "runtimeMode" | "onEvent">;
const sessionTargets = new Map<string, ApiTarget>();
const historyBySession = new Map<string, ModelMessage[]>();
const sessionSettings = new Map<string, SessionSettings>();
const pendingApprovals = new Map<string, Map<number, (allowed: boolean) => void>>();
let apiToolsModule: typeof import("./apiTools") | undefined;
const MAX_HISTORY_CHARS = 1024 * 1024;

function sameTarget(a: ApiTarget, b: ApiTarget): boolean {
  return a.cwd === b.cwd && a.model === b.model && a.providerAccountId === b.providerAccountId;
}

export function boundedApiHistory(messages: ModelMessage[]): ModelMessage[] {
  const sizes = messages.map((message) => JSON.stringify(message).length + 1);
  let total = sizes.reduce((sum, size) => sum + size, 1);
  let start = 0;
  for (let index = 1; index < messages.length; index++) {
    if (messages[index].role !== "user") continue;
    if (total <= MAX_HISTORY_CHARS) break;
    while (start < index) total -= sizes[start++];
  }
  return messages.slice(start);
}

function endpointModel(modelId: string, endpoints: readonly CustomEndpoint[]) {
  const parsed = modelId.startsWith("api:")
    ? parseCompatModelId(`compat-${modelId.slice(4)}`)
    : parseCompatModelId(modelId);
  const ep = endpoints.find((entry) => entry.id === parsed.endpointId);
  return { ep, activeModel: (parsed.subModelId || ep?.modelId || modelId).trim() };
}

function routeChanged(model: string, before: LocalConfig, after: LocalConfig): boolean {
  if (model.startsWith(API_PROVIDER_MODEL_PREFIX)) {
    switch (model.split(":").slice(2).join(":")) {
      case "lmstudio-local":
        return before.lmstudioBaseURL !== after.lmstudioBaseURL || before.lmstudioModelId !== after.lmstudioModelId;
      case "mlx-local":
        return before.mlxBaseURL !== after.mlxBaseURL || before.mlxModelId !== after.mlxModelId;
      case "ollama-local":
        return before.ollamaBaseURL !== after.ollamaBaseURL || before.ollamaModelId !== after.ollamaModelId;
      case "openai-compatible-custom":
        return before.openaiCompatibleBaseURL !== after.openaiCompatibleBaseURL ||
          before.openaiCompatibleModelId !== after.openaiCompatibleModelId;
      case "openrouter-custom":
        return before.openrouterModelId !== after.openrouterModelId;
      default:
        return false;
    }
  }
  const previous = endpointModel(model, before.customEndpoints ?? []);
  const current = endpointModel(model, after.customEndpoints ?? []);
  return previous.ep?.baseURL !== current.ep?.baseURL ||
    previous.ep?.protocol !== current.ep?.protocol ||
    previous.activeModel !== current.activeModel;
}

async function resolveApiModel(
  modelId: string,
  endpoints: readonly CustomEndpoint[],
  requireConfigured = false,
): Promise<LanguageModel> {
  if (modelId.startsWith(API_PROVIDER_MODEL_PREFIX)) {
    const raw = modelId.slice(API_PROVIDER_MODEL_PREFIX.length);
    const colonIndex = raw.indexOf(":");
    const provider = raw.slice(0, colonIndex) as ProviderId;
    const chatModelId = raw.slice(colonIndex + 1);
    const keys = await getAllKeys();
    const local = localProviderConfig();
    if (
      colonIndex <= 0 ||
      !availableProviderModels(keys, local).some(
        (model) => model.provider === provider && model.id === chatModelId,
      )
    ) {
      throw new Error(`API model is not configured: ${modelId}`);
    }
    const { buildConfiguredLanguageModel } = await import(
      "@/modules/ai/lib/agent"
    );
    return buildConfiguredLanguageModel(chatModelId, keys, local);
  }

  const { ep, activeModel } = endpointModel(modelId, endpoints);

  if (ep) {
    const key = (await getCustomEndpointKey(ep.id)) ?? "";
    if (ep.protocol === "anthropic-messages") {
      const { createAnthropic } = await import("@ai-sdk/anthropic");
      return createAnthropic({
        baseURL: ep.baseURL,
        apiKey: key,
        headers: key
          ? { "x-api-key": key, "anthropic-version": "2023-06-01" }
          : undefined,
      })(activeModel);
    }

    const { createOpenAICompatible } = await import(
      "@ai-sdk/openai-compatible"
    );
    return createOpenAICompatible({
      name: ep.name || "api-compatible",
      baseURL: ep.baseURL,
      apiKey: key || undefined,
      headers: key ? { "api-key": key } : undefined,
      fetch: localProxyFetch,
    })(activeModel);
  }

  if (requireConfigured) throw new Error("KIT_MEMORY_MODEL_UNSUPPORTED");
  if (modelId.startsWith("api:") || isCompatModelId(modelId))
    throw new Error("The selected API endpoint is not configured.");
  // Fallback to generic OpenAI compatible if no endpoint matched
  const { createOpenAICompatible } = await import("@ai-sdk/openai-compatible");
  return createOpenAICompatible({
    name: "openai-compatible",
    baseURL: "https://api.openai.com/v1",
    fetch: localProxyFetch,
  })(activeModel);
}

export async function sendApiTurn(input: SendTurnInput): Promise<void> {
  assertHarnessMemoryTarget(input.projectMemory, input.cwd);
  const source = input.projectMemory?.modelSource;
  if (input.projectMemory && (!source?.prepare || isRemoteProjectPath(input.cwd) ||
      /^[/\\]{2}/.test(input.cwd)))
    throw new Error("KIT_MEMORY_CONTEXT_UNSUPPORTED");
  // Cancel previous running turn on the same session if any
  activeControllers.get(input.sessionId)?.abort();

  const previous = sessionTargets.get(input.sessionId);
  if (previous && !sameTarget(previous, input)) {
    historyBySession.delete(input.sessionId);
    void apiToolsModule?.forgetApiTools(input.sessionId).catch(() => {});
  }
  sessionTargets.set(input.sessionId, {
    cwd: input.cwd,
    model: input.model,
    providerAccountId: input.providerAccountId,
  });
  const controller = new AbortController();
  activeControllers.set(input.sessionId, controller);
  sessionSettings.delete(input.sessionId);

  input.onEvent({ type: "session.started" });
  input.onAccepted?.();

  const turnId = `api-turn-${Date.now()}`;
  input.onEvent({ type: "turn.started", providerTurnId: turnId });
  // An SSH turn holds a helper session for its tools until it ends.
  let remoteLease: { release: () => void } | null = null;
  try {
    if (input.networkAllowlist != null)
      throw new Error("API agents do not support the requested network sandbox.");
    const customEndpoints = usePreferencesStore.getState().customEndpoints ?? [];
    const model = await resolveApiModel(input.model, customEndpoints, !!source);

    if (controller.signal.aborted) {
      input.onEvent({ type: "session.ended", code: 0 });
      return;
    }
    const history: ModelMessage[] = [
      ...(historyBySession.get(input.sessionId) ?? []),
      { role: "user", content: input.text },
    ];

    const { runApiAgentLoop } = await import("./apiAgentLoop");
    const apiTools = await import("./apiTools");
    apiToolsModule = apiTools;
    const { buildStableSystem } = await import("@/modules/ai/lib/agent");
    if (controller.signal.aborted) {
      input.onEvent({ type: "session.ended", code: 0 });
      return;
    }
    let target = apiTools.localApiToolTarget(input.cwd);
    if (isRemoteProjectPath(input.cwd)) {
      const lease = await apiTools
        .acquireRemoteApiTools(input.cwd)
        .catch(() => null);
      remoteLease = lease;
      if (controller.signal.aborted) {
        input.onEvent({ type: "session.ended", code: 0 });
        return;
      }
      target = lease?.target ?? null;
      if (!target?.shell) input.onEvent({
        type: "status",
        text: t(target ? "harness.apiRemoteNoShell" : "harness.apiRemoteChatOnly"),
      });
    }
    const context = apiTools.apiToolContext(
      input.sessionId,
      input.cwd,
      input.model,
      target,
      input.providerAccountId,
    );
    const tools = context
      ? apiTools.buildApiTools(context, { shell: target?.shell })
      : undefined;
    const { retireFileToolRun } = await import("@/modules/ai/lib/fileToolApprovals");
    let response: ModelMessage[];
    let memory: PreparedAiMemoryInput | undefined;
    const check = () => {
      if (controller.signal.aborted || activeControllers.get(input.sessionId) !== controller)
        throw new Error("Project memory: cancelled");
      source?.assertCurrent();
    };
    try {
      let messages = history;
      if (source?.prepare) {
        assertAiProjectKitMemoryTarget(source, target);
        const modelId = input.model.startsWith(API_PROVIDER_MODEL_PREFIX)
          ? input.model.split(":").slice(2).join(":")
          : input.model;
        memory = await source.prepare(modelId, check);
        messages = [...history.slice(0, -1), { role: "user", content: [
          { type: "text", text: memory.packet.text },
          { type: "text", text: input.text },
        ] }];
      }
      check();
      sessionSettings.set(input.sessionId, {
        runtimeMode: input.runtimeMode,
        onEvent: input.onEvent,
      });
      response = await runApiAgentLoop({
        model,
        messages,
        tools,
        system: buildStableSystem(input.model, null, undefined, null),
        signal: controller.signal,
        onEvent: input.onEvent,
        showApprovals: input.runtimeMode !== "full-access",
        onApproval: ({ requestId }) => {
          if (input.runtimeMode === "full-access") return Promise.resolve(true);
          return new Promise<boolean>((resolve) => {
            if (controller.signal.aborted) return resolve(false);
            let session = pendingApprovals.get(input.sessionId);
            if (!session) {
              session = new Map();
              pendingApprovals.set(input.sessionId, session);
            }
            const owned = session;
            const finish = (allowed: boolean) => {
              controller.signal.removeEventListener("abort", abort);
              if (owned.get(requestId) === finish) owned.delete(requestId);
              if (!owned.size && pendingApprovals.get(input.sessionId) === owned) pendingApprovals.delete(input.sessionId);
              resolve(allowed);
            };
            const abort = () => finish(false);
            owned.set(requestId, finish);
            controller.signal.addEventListener("abort", abort, { once: true });
            if (controller.signal.aborted) abort();
          });
        },
      });
      if (memory && response.some((message) => message.role === "assistant"))
        memory.acknowledge();
    } finally {
      memory?.settle();
      if (tools) retireFileToolRun(tools);
    }

    if (controller.signal.aborted) {
      input.onEvent({ type: "session.ended", code: 0 });
      return;
    }

    if (response.length && activeControllers.get(input.sessionId) === controller) {
      historyBySession.set(input.sessionId, boundedApiHistory([...history, ...response]));
    }

    input.onEvent({ type: "message.completed" });
    input.onEvent({ type: "session.ended", code: 0 });
  } catch (err) {
    if (controller.signal.aborted) {
      input.onEvent({ type: "session.ended", code: 0 });
      return;
    }
    const message = err instanceof Error ? err.message : String(err);
    input.onEvent({ type: "session.error", message });
    input.onEvent({ type: "session.ended", code: 1 });
    throw err;
  } finally {
    remoteLease?.release();
    if (activeControllers.get(input.sessionId) === controller) {
      activeControllers.delete(input.sessionId);
    }
  }
}

export async function cancelApiTurn(sessionId: string): Promise<void> {
  const controller = activeControllers.get(sessionId);
  if (controller) {
    controller.abort();
    activeControllers.delete(sessionId);
  }
}

export async function steerApiTurn(input: SteerTurnInput): Promise<void> {
  const settings = sessionSettings.get(input.sessionId);
  const target = sessionTargets.get(input.sessionId);
  if (!settings || !target || !sameTarget(target, input)) {
    throw new HarnessSteerRejectedError("Start a new API turn for this session and target.");
  }
  return sendApiTurn({
    ...input,
    runtimeMode: settings.runtimeMode,
    onEvent: settings.onEvent,
  });
}

export function respondApiApproval(
  sessionId: string,
  requestId: number,
  decision: ApprovalDecision,
): void {
  pendingApprovals.get(sessionId)?.get(requestId)?.(decision === "allow");
}

export async function stopApiSession(sessionId: string): Promise<void> {
  sessionSettings.delete(sessionId);
  if (!historyBySession.has(sessionId)) sessionTargets.delete(sessionId);
  void cancelApiTurn(sessionId);
  await apiToolsModule?.forgetApiTools(sessionId);
}

export async function forgetApiSession(sessionId: string): Promise<void> {
  sessionTargets.delete(sessionId);
  historyBySession.delete(sessionId);
  await stopApiSession(sessionId);
}

export function bindApiSession(
  _threadId: string,
  _providerSessionId: string,
  _cwd: string,
): void {
  // Stateless resume
}

function localProviderConfig() {
  const prefs = usePreferencesStore.getState();
  return {
    lmstudioBaseURL: prefs.lmstudioBaseURL,
    lmstudioModelId: prefs.lmstudioModelId,
    mlxBaseURL: prefs.mlxBaseURL,
    mlxModelId: prefs.mlxModelId,
    ollamaBaseURL: prefs.ollamaBaseURL,
    ollamaModelId: prefs.ollamaModelId,
    openaiCompatibleBaseURL: prefs.openaiCompatibleBaseURL,
    openaiCompatibleModelId: prefs.openaiCompatibleModelId,
    openrouterModelId: prefs.openrouterModelId,
    customEndpoints: prefs.customEndpoints,
  };
}

type LocalConfig = ReturnType<typeof localProviderConfig>;

const filled = (value: string | undefined) => !!value?.trim();

/**
 * Every chat model a configured provider can serve without the OAuth agents,
 * which already have their own tabs: cloud providers with a saved key, plus
 * OpenRouter, LM Studio, MLX, Ollama and the OpenAI-compatible slot once
 * their model id (and base URL) is set. Custom and third-party endpoints are
 * listed separately from the endpoint list.
 */
function availableProviderModels(
  keys: Awaited<ReturnType<typeof getAllKeys>>,
  local: LocalConfig,
) {
  // A third-party connection also saves the provider key; its endpoint
  // already lists the models, so the built-in entries would be duplicates.
  const viaEndpoint = new Set(
    (local.customEndpoints ?? []).flatMap((endpoint) =>
      endpoint.providerType ? [endpoint.providerType] : [],
    ),
  );
  return MODELS.filter((model) => {
    const provider: ProviderId = model.provider;
    if (provider === "harness" || viaEndpoint.has(provider)) return false;
    if (providerNeedsKey(provider) && !keys[provider]) return false;
    switch (model.id) {
      case "openrouter-custom":
        return filled(local.openrouterModelId);
      case "openai-compatible-custom":
        return (
          filled(local.openaiCompatibleBaseURL) &&
          filled(local.openaiCompatibleModelId)
        );
      case "lmstudio-local":
        return filled(local.lmstudioModelId);
      case "mlx-local":
        return filled(local.mlxModelId);
      case "ollama-local":
        return filled(local.ollamaModelId);
      default:
        return providerNeedsKey(provider);
    }
  });
}

function providerModelLabel(model: (typeof MODELS)[number], local: LocalConfig) {
  const configured: Partial<Record<string, string>> = {
    "openrouter-custom": local.openrouterModelId,
    "openai-compatible-custom": local.openaiCompatibleModelId,
    "lmstudio-local": local.lmstudioModelId,
    "mlx-local": local.mlxModelId,
    "ollama-local": local.ollamaModelId,
  };
  const id = configured[model.id]?.trim();
  return id ? `${model.label}: ${id}` : model.label;
}

export async function refreshApiCatalog(): Promise<void> {
  const endpoints = usePreferencesStore.getState().customEndpoints ?? [];
  syncCustomEndpointsToHarness(endpoints);
  const keys = await getAllKeys().catch(() => null);
  if (!keys) return;
  const local = localProviderConfig();
  syncKeyedProvidersToHarness(
    availableProviderModels(keys, local).map((model) => ({
      id: model.id,
      provider: model.provider,
      providerName: getProvider(model.provider).label,
      label: providerModelLabel(model, local),
      contextWindow: MODEL_CONTEXT_LIMITS[model.id],
    })),
  );
}

export const apiAdapter: HarnessAdapter = {
  id: "api",
  projectMemory: "model-response",
  live: true,
  canSteer: false,
  sendTurn: sendApiTurn,
  steerTurn: steerApiTurn,
  cancelTurn: cancelApiTurn,
  respondApproval: respondApiApproval,
  stopSession: stopApiSession,
  forgetSession: forgetApiSession,
  bindSession: bindApiSession,
  refreshCatalog: refreshApiCatalog,
};

let registered = false;

export function ensureApiRegistered(): void {
  if (registered) return;
  registerHarness(apiAdapter);
  registered = true;
  // A key saved or removed in Settings changes which API models exist.
  const changed = () => {
    retireApiMemoryTargets();
    void refreshApiCatalog();
  };
  void onKeysChanged(changed).catch(() => undefined);
  usePreferencesStore.subscribe((state, previous) => {
    if (
      state.customEndpoints !== previous.customEndpoints ||
      state.lmstudioBaseURL !== previous.lmstudioBaseURL ||
      state.mlxBaseURL !== previous.mlxBaseURL ||
      state.ollamaBaseURL !== previous.ollamaBaseURL ||
      state.openaiCompatibleBaseURL !== previous.openaiCompatibleBaseURL ||
      state.lmstudioModelId !== previous.lmstudioModelId ||
      state.mlxModelId !== previous.mlxModelId ||
      state.ollamaModelId !== previous.ollamaModelId ||
      state.openaiCompatibleModelId !== previous.openaiCompatibleModelId ||
      state.openrouterModelId !== previous.openrouterModelId
    ) {
      for (const [sessionId, target] of sessionTargets) {
        if (routeChanged(target.model, previous, state))
          void forgetApiSession(sessionId).catch(() => {});
      }
      changed();
    }
  });
  void refreshApiCatalog();
}
