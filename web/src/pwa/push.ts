// Browser Web Push VAPID registration helpers isolated from UI components.

import type { HubApiClient, PushSubscriptionRecord } from "../api";

function urlBase64ToUint8Array(base64String: string): Uint8Array<ArrayBuffer> {
  const padding = "=".repeat((4 - (base64String.length % 4)) % 4);
  const base64 = (base64String + padding).replace(/-/g, "+").replace(/_/g, "/");
  const rawData = window.atob(base64);
  const buffer = new ArrayBuffer(rawData.length);
  const outputArray = new Uint8Array(buffer);
  for (let i = 0; i < rawData.length; i += 1) {
    outputArray[i] = rawData.charCodeAt(i);
  }
  return outputArray;
}

export function isWebPushSupported(): boolean {
  return (
    typeof window !== "undefined" &&
    "serviceWorker" in navigator &&
    "PushManager" in window &&
    "Notification" in window
  );
}

export async function subscribeWebPush(
  api: HubApiClient,
  opts: {
    deviceLabel: string;
    previewMode: "full" | "discreet";
    quietHoursStart?: string;
    quietHoursEnd?: string;
  },
): Promise<PushSubscriptionRecord> {
  if (!isWebPushSupported()) {
    throw new Error("Este navegador não suporta notificações Web Push.");
  }

  const permission = await Notification.requestPermission();
  if (permission !== "granted") {
    throw new Error("Permissão de notificação negada pelo navegador.");
  }

  const vapid = await api.getVapidPublicKey();
  if (!vapid.enabled || !vapid.public_key) {
    throw new Error("Chave VAPID não configurada no servidor.");
  }

  const registration = await navigator.serviceWorker.ready;
  let sub = await registration.pushManager.getSubscription();
  if (!sub) {
    sub = await registration.pushManager.subscribe({
      userVisibleOnly: true,
      applicationServerKey: urlBase64ToUint8Array(vapid.public_key),
    });
  }

  const json = sub.toJSON();
  const p256dh = json.keys?.p256dh;
  const auth = json.keys?.auth;
  if (!sub.endpoint || !p256dh || !auth) {
    throw new Error("Assinatura push incompleta retornada pelo navegador.");
  }

  return api.createPushSubscription({
    endpoint: sub.endpoint,
    keys: { p256dh, auth },
    device_label: opts.deviceLabel,
    preview_mode: opts.previewMode,
    quiet_hours_start: opts.quietHoursStart || undefined,
    quiet_hours_end: opts.quietHoursEnd || undefined,
    // Quiet hours are local wall-clock times; the hub needs the offset to apply them.
    quiet_hours_utc_offset_minutes: -new Date().getTimezoneOffset(),
  });
}

export async function unsubscribeWebPush(
  api: HubApiClient,
  subscriptionId?: string,
): Promise<void> {
  if (isWebPushSupported()) {
    const registration = await navigator.serviceWorker.ready;
    const sub = await registration.pushManager.getSubscription();
    if (sub) {
      await sub.unsubscribe().catch(() => {});
    }
  }
  if (subscriptionId) {
    await api.deletePushSubscription(subscriptionId);
  }
}

/**
 * Removes this browser's push registration from the hub and the browser. Used on logout so a
 * shared device stops receiving the signed-out account's notifications. Best effort: it must
 * never block the logout itself.
 */
export async function removeCurrentDevicePush(api: HubApiClient): Promise<void> {
  if (!isWebPushSupported()) return;
  try {
    const registration = await navigator.serviceWorker.getRegistration();
    const sub = await registration?.pushManager.getSubscription();
    if (!sub) return;

    // Delete server-side first, while the session cookie is still valid.
    const records = await api.listPushSubscriptions().catch(() => []);
    const match = records.find((r) => r.endpoint === sub.endpoint);
    if (match) {
      await api.deletePushSubscription(match.id).catch(() => {});
    }
    await sub.unsubscribe().catch(() => {});
  } catch {
    // Ignore: logout proceeds regardless.
  }
}
