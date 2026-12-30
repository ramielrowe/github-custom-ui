import { createHmac, timingSafeEqual } from "node:crypto";

export function validSignature(secret: string, body: Buffer, header: string | undefined): boolean {
  if (!header) return false;
  const expected = Buffer.from(`sha256=${createHmac("sha256", secret).update(body).digest("hex")}`);
  const actual = Buffer.from(header);
  return expected.length === actual.length && timingSafeEqual(expected, actual);
}

export interface Delivery {
  /** Kept as text: real IDs are too large for a JavaScript number. */
  id: string;
  guid: string;
  delivered_at: string;
  status_code: number;
}

export function parseDeliveries(text: string): Delivery[] {
  return JSON.parse(text.replace(/"id":\s*(\d+)/g, '"id":"$1"')) as Delivery[];
}

/** Picks one delivery for each event that never arrived. GitHub keeps them for three days. */
export function missedDeliveries(deliveries: Delivery[], now = Date.now()): Delivery[] {
  const oldest = now - 3 * 24 * 60 * 60 * 1000;
  const arrived = new Set(
    deliveries.filter((item) => item.status_code >= 200 && item.status_code < 300).map((item) => item.guid),
  );
  const missed = new Map<string, Delivery>();
  for (const item of deliveries) {
    if (!arrived.has(item.guid) && Date.parse(item.delivered_at) > oldest) missed.set(item.guid, item);
  }
  return [...missed.values()];
}
