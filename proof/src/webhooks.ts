import { createHmac, timingSafeEqual } from "node:crypto";

export function validSignature(secret: string, body: Buffer, header: string | undefined): boolean {
  if (!header) return false;
  const expected = Buffer.from(`sha256=${createHmac("sha256", secret).update(body).digest("hex")}`);
  const actual = Buffer.from(header);
  return expected.length === actual.length && timingSafeEqual(expected, actual);
}

/** Finds a delivery in GitHub's list. IDs stay text, because real ones are too large for a JavaScript number. */
export function deliveryId(list: string, guid: string): string | undefined {
  const items = JSON.parse(list.replace(/"id":\s*(\d+)/g, '"id":"$1"')) as { id: string; guid: string }[];
  return items.find((item) => item.guid === guid)?.id;
}
