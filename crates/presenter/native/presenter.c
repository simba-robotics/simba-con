/* FreeRDP SDK adapter for the native Rust compositor. No windowing toolkit or browser. */
#include <freerdp/client.h>
#include <freerdp/client/cliprdr.h>
#include <freerdp/client/cmdline.h>
#include <freerdp/freerdp.h>
#include <freerdp/gdi/gdi.h>
#include <freerdp/input.h>
#include <freerdp/settings.h>
#include <winpr/synch.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct { uint16_t kind, a, b, c; } Input;
typedef void (*Paint)(void*, const uint8_t*, uint32_t, uint32_t, uint32_t);
typedef size_t (*ReadClip)(void*, uint8_t*, size_t);
typedef void (*WriteClip)(void*, const uint8_t*, size_t);
typedef int (*Poll)(void*, Input*);
typedef struct {
    rdpClientContext common; /* Must remain the first field for SDK channel handlers. */
    void* user;
    Paint paint;
    Poll poll;
    ReadClip read_clip;
    WriteClip write_clip;
    CRITICAL_SECTION clip_lock;
    CliprdrClientContext* clip;
    char* original_host;
    UINT32 original_port;
} SimbaContext;

#include "clipboard.inc"

static BOOL begin(rdpContext* c) {
    c->gdi->primary->hdc->hwnd->invalid->null = TRUE;
    return TRUE;
}

static BOOL end(rdpContext* c) {
    rdpGdi* gdi = c->gdi;
    SimbaContext* app = (SimbaContext*)c;
    if (gdi->primary_buffer && !gdi->primary->hdc->hwnd->invalid->null)
        app->paint(app->user, gdi->primary_buffer, gdi->width, gdi->height, gdi->stride);
    return TRUE;
}

static BOOL resize(rdpContext* c) {
    UINT32 w = freerdp_settings_get_uint32(c->settings, FreeRDP_DesktopWidth);
    UINT32 h = freerdp_settings_get_uint32(c->settings, FreeRDP_DesktopHeight);
    if (!w || !h || w > 8192 || h > 8192 || (uint64_t)w * h > 32ULL * 1024 * 1024) return FALSE;
    return gdi_resize(c->gdi, w, h);
}

static BOOL prepare(freerdp* instance) {
    rdpContext* c = instance->context;
    return PubSub_SubscribeChannelConnected(c->pubSub, channel_connected) >= 0 &&
           PubSub_SubscribeChannelDisconnected(c->pubSub, channel_disconnected) >= 0;
}

static BOOL connected(freerdp* instance) {
    if (!gdi_init(instance, PIXEL_FORMAT_RGBA32)) return FALSE;
    rdpUpdate* update = instance->context->update;
    update->BeginPaint = begin;
    update->EndPaint = end;
    update->DesktopResize = resize;
    return TRUE;
}

static void disconnected(freerdp* instance) {
    rdpContext* c = instance->context;
    PubSub_UnsubscribeChannelConnected(c->pubSub, channel_connected);
    PubSub_UnsubscribeChannelDisconnected(c->pubSub, channel_disconnected);
    if (c->gdi) gdi_free(instance);
}

static BOOL redirect(freerdp* instance) {
    SimbaContext* app = (SimbaContext*)instance->context;
    rdpSettings* s = instance->context->settings;
    /* GDM's routing token stays with the RDP engine. Every TCP connection uses
       the original local tunnel or the original reserved proxy hostname. */
    return app->original_host &&
        freerdp_settings_set_string(s, FreeRDP_ServerHostname, app->original_host) &&
        freerdp_settings_set_uint32(s, FreeRDP_ServerPort, app->original_port) &&
        freerdp_settings_set_uint32(s, FreeRDP_TargetNetAddressCount, 0);
}

static BOOL init(freerdp* instance, rdpContext* context) {
    (void)context;
    instance->PreConnect = prepare;
    instance->PostConnect = connected;
    instance->PostDisconnect = disconnected;
    instance->Redirect = redirect;
    /* A GUI supplies credentials or uses the xrdp greeter. Never read the terminal. */
    instance->AuthenticateEx = NULL;
    return TRUE;
}

static BOOL deliver(rdpContext* c, Input e) {
    rdpInput* dev = c->input;
    SimbaContext* app = (SimbaContext*)c;
    switch (e.kind) {
        case 1: return freerdp_input_send_mouse_event(dev, e.c, e.a, e.b);
        case 2: return freerdp_input_send_keyboard_event(dev, e.b, (UINT8)e.a);
        case 3: return freerdp_input_send_unicode_keyboard_event(dev, 0, e.a) &&
                       freerdp_input_send_unicode_keyboard_event(dev, KBD_FLAGS_RELEASE, e.a);
        case 4:
            EnterCriticalSection(&app->clip_lock);
            if (app->clip) (void)announce_text(app->clip);
            LeaveCriticalSection(&app->clip_lock);
            return TRUE;
        case 5: {
            if (!c->gdi || !c->update->SuppressOutput) return TRUE;
            RECTANGLE_16 area = {0, 0, (UINT16)(c->gdi->width - 1), (UINT16)(c->gdi->height - 1)};
            if (e.a) (void)c->update->SuppressOutput(c, 0, NULL);
            else {
                (void)c->update->SuppressOutput(c, 1, &area);
                if (c->update->RefreshRect) (void)c->update->RefreshRect(c, 1, &area);
            }
            return TRUE;
        }
        default: return FALSE;
    }
}

#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
int simba_desktop_run_v2(int argc, char** argv, void* user, Paint paint, Poll poll, ReadClip read_clip, WriteClip write_clip, char* msg, size_t cap) {
    RDP_CLIENT_ENTRY_POINTS entries = {0};
    entries.Size = sizeof(entries);
    entries.Version = RDP_CLIENT_INTERFACE_VERSION;
    entries.ContextSize = sizeof(SimbaContext);
    entries.ClientNew = init;
    rdpContext* c = freerdp_client_context_new(&entries);
    if (!c) { snprintf(msg, cap, "unable to allocate RDP context"); return 1; }
    SimbaContext* app = (SimbaContext*)c;
    app->user = user;
    app->paint = paint;
    app->poll = poll;
    app->read_clip = read_clip; app->write_clip = write_clip;
    InitializeCriticalSection(&app->clip_lock);
    int result = 1;
    if (freerdp_client_settings_parse_command_line(c->settings, argc, argv, FALSE) != 0) {
        snprintf(msg, cap, "unsupported viewer arguments"); goto done;
    }
    const char* host = freerdp_settings_get_string(c->settings, FreeRDP_ServerHostname);
    if (!host) { snprintf(msg, cap, "missing tunnel endpoint"); goto done; }
    app->original_host = malloc(strlen(host) + 1);
    if (!app->original_host) { snprintf(msg, cap, "out of memory"); goto done; }
    memcpy(app->original_host, host, strlen(host) + 1);
    app->original_port = freerdp_settings_get_uint32(c->settings, FreeRDP_ServerPort);
    if (!freerdp_settings_set_bool(c->settings, FreeRDP_SoftwareGdi, TRUE) ||
        !freerdp_settings_set_uint32(c->settings, FreeRDP_TcpConnectTimeout, 8000)) {
        snprintf(msg, cap, "could not initialize renderer"); goto done;
    }
    if (!freerdp_connect(c->instance)) goto failed;
    while (!freerdp_shall_disconnect_context(c)) {
        HANDLE handles[MAXIMUM_WAIT_OBJECTS];
        DWORD count = freerdp_get_event_handles(c, handles, MAXIMUM_WAIT_OBJECTS);
        if (!count || WaitForMultipleObjects(count, handles, FALSE, 8) == WAIT_FAILED ||
            !freerdp_check_event_handles(c)) goto failed;
        for (unsigned i = 0; i < 256; i++) {
            Input e = {0};
            int next = poll(user, &e);
            if (next < 0) goto success;
            if (next == 0) break;
            if (!deliver(c, e)) goto failed;
        }
    }
success:
    result = 0;
    goto close_session;
failed:
    snprintf(msg, cap, "%s", freerdp_get_last_error_name(freerdp_get_last_error(c)));
close_session:
    freerdp_disconnect(c->instance);
done:
    DeleteCriticalSection(&app->clip_lock);
    free(app->original_host);
    freerdp_client_context_free(c);
    return result;
}
