import type { ErrorCode, ErrorDetail, ErrorResponse } from "./api.generated.ts";

/** Why a request failed. `message` is safe to show to the person. */
export class ApiError extends Error {
  override name = "ApiError";
  /** `unreachable` means that no answer came from the backend. */
  readonly code: ErrorCode | "unreachable";
  /** When to try again, if the code is `rate_limited`. */
  readonly retryAt: Date | null;

  constructor(detail: Omit<ErrorDetail, "code"> & { code: ErrorCode | "unreachable" }) {
    super(detail.message);
    this.code = detail.code;
    this.retryAt = detail.retryAt === null ? null : new Date(detail.retryAt);
  }
}

const unreachable = () =>
  new ApiError({ code: "unreachable", message: "The backend cannot be reached.", retryAt: null });

/** Unwraps an answer of the API client. Everything it throws is an `ApiError`, apart from aborts. */
export async function unwrap<T>(
  request: Promise<{ data?: T; error?: ErrorResponse; response: Response }>,
): Promise<T> {
  let answer: Awaited<typeof request>;
  try {
    answer = await request;
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError") throw error;
    throw unreachable();
  }
  if (answer.response.ok) return answer.data as T;
  // A proxy in front of the backend can answer with something else than the API's errors.
  throw answer.error?.error?.code ? new ApiError(answer.error.error) : unreachable();
}
