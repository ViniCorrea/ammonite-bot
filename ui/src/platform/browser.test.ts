// Testes unitários da degradação da Notification API no adaptador de navegador.
import { browserAdapter } from "./browser";

afterEach(() => {
  vi.unstubAllGlobals();
});

it("degrades_to_unsupported_and_noops_when_Notification_is_missing", async () => {
  vi.stubGlobal("Notification", undefined);

  expect(await browserAdapter.notificationPermission()).toBe("unsupported");
  expect(await browserAdapter.requestNotificationPermission()).toBe("unsupported");
  await expect(browserAdapter.notify("Title", "Body")).resolves.toBeUndefined();
});

it("does_not_construct_Notification_when_permission_is_denied", async () => {
  const ctor = vi.fn();
  class DeniedNotification {
    static permission = "denied";
    static requestPermission = vi.fn(async () => "denied");
    constructor(title: string, options?: NotificationOptions) {
      ctor(title, options);
    }
  }
  vi.stubGlobal("Notification", DeniedNotification);

  expect(await browserAdapter.notificationPermission()).toBe("denied");
  await browserAdapter.notify("Title", "Body");
  expect(ctor).not.toHaveBeenCalled();
});

it("requests_permission_and_skips_notify_when_permission_is_default", async () => {
  const ctor = vi.fn();
  const requestPermission = vi.fn(async () => "granted");
  class DefaultNotification {
    static permission = "default";
    static requestPermission = requestPermission;
    constructor(title: string, options?: NotificationOptions) {
      ctor(title, options);
    }
  }
  vi.stubGlobal("Notification", DefaultNotification);

  expect(await browserAdapter.notificationPermission()).toBe("default");
  await browserAdapter.notify("Title", "Body");
  expect(ctor).not.toHaveBeenCalled();

  expect(await browserAdapter.requestNotificationPermission()).toBe("granted");
  expect(requestPermission).toHaveBeenCalledTimes(1);
});

it("constructs_Notification_with_title_and_body_when_permission_is_granted", async () => {
  const ctor = vi.fn();
  class GrantedNotification {
    static permission = "granted";
    static requestPermission = vi.fn(async () => "granted");
    constructor(title: string, options?: NotificationOptions) {
      ctor(title, options);
    }
  }
  vi.stubGlobal("Notification", GrantedNotification);

  expect(await browserAdapter.notificationPermission()).toBe("granted");
  await browserAdapter.notify("Artifacts Control", "Notifications are working.");
  expect(ctor).toHaveBeenCalledWith("Artifacts Control", { body: "Notifications are working." });
});

it("catches_errors_from_Notification_constructor_permission_and_requestPermission", async () => {
  class ThrowingNotification {
    static permission = "granted";
    static requestPermission = vi.fn(async () => {
      throw new Error("permission prompt blocked");
    });
    constructor() {
      throw new TypeError("Illegal constructor");
    }
  }
  vi.stubGlobal("Notification", ThrowingNotification);

  await expect(browserAdapter.notify("Title", "Body")).resolves.toBeUndefined();
  expect(await browserAdapter.requestNotificationPermission()).toBe("denied");

  // Getter de `permission` que lança exceção degrada para `"unsupported"`.
  class BrokenPermissionNotification {
    static get permission(): string {
      throw new Error("security error");
    }
  }
  vi.stubGlobal("Notification", BrokenPermissionNotification);

  expect(await browserAdapter.notificationPermission()).toBe("unsupported");
});
