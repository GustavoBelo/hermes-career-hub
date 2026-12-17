import { afterEach, describe, expect, it, vi } from "vitest";
import type { HubApiClient, PushSubscriptionRecord } from "../api";
import { removeCurrentDevicePush } from "./push";

function installBrowserPush(endpoint: string | null, calls: string[]) {
  const sub = endpoint
    ? {
        endpoint,
        unsubscribe: vi.fn(async () => {
          calls.push("browser.unsubscribe");
          return true;
        }),
      }
    : null;
  Object.defineProperty(navigator, "serviceWorker", {
    configurable: true,
    value: {
      getRegistration: async () => ({ pushManager: { getSubscription: async () => sub } }),
    },
  });
  Object.defineProperty(window, "PushManager", { configurable: true, value: class {} });
  Object.defineProperty(window, "Notification", { configurable: true, value: class {} });
}

afterEach(() => {
  Reflect.deleteProperty(navigator, "serviceWorker");
  Reflect.deleteProperty(window, "PushManager");
  Reflect.deleteProperty(window, "Notification");
});

describe("removeCurrentDevicePush", () => {
  it("deletes the matching hub subscription, then unsubscribes the browser", async () => {
    const calls: string[] = [];
    installBrowserPush("https://push.example.com/abc", calls);
    const api = {
      listPushSubscriptions: async () =>
        [
          { id: "other", endpoint: "https://push.example.com/other" },
          { id: "mine", endpoint: "https://push.example.com/abc" },
        ] as PushSubscriptionRecord[],
      deletePushSubscription: async (id: string) => {
        calls.push(`hub.delete:${id}`);
      },
    } as unknown as HubApiClient;

    await removeCurrentDevicePush(api);
    expect(calls).toEqual(["hub.delete:mine", "browser.unsubscribe"]);
  });

  it("does nothing without a browser subscription and never throws", async () => {
    const calls: string[] = [];
    installBrowserPush(null, calls);
    const api = {
      listPushSubscriptions: async () => {
        throw new Error("should not be called");
      },
    } as unknown as HubApiClient;
    await expect(removeCurrentDevicePush(api)).resolves.toBeUndefined();
    expect(calls).toEqual([]);
  });

  it("still unsubscribes the browser when the hub call fails", async () => {
    const calls: string[] = [];
    installBrowserPush("https://push.example.com/abc", calls);
    const api = {
      listPushSubscriptions: async () => {
        throw new Error("network down");
      },
    } as unknown as HubApiClient;
    await removeCurrentDevicePush(api);
    expect(calls).toEqual(["browser.unsubscribe"]);
  });
});
