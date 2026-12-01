/* Text-only CLIPRDR. The local UI decides when to offer text. */
#define SIMBA_UNICODETEXT 13
#define SIMBA_CLIP_LIMIT (2U * 1024U * 1024U)

static UINT announce_text(CliprdrClientContext* clip) {
    SimbaContext* app = clip->custom;
    CLIPRDR_FORMAT format = { .formatId = SIMBA_UNICODETEXT };
    CLIPRDR_FORMAT_LIST list = {0};
    list.common.msgType = CB_FORMAT_LIST;
    if (app->read_clip(app->user, NULL, 0) > 0) {
        list.numFormats = 1; list.formats = &format;
    }
    return clip->ClientFormatList(clip, &list);
}

static UINT clip_ready(CliprdrClientContext* clip, const CLIPRDR_MONITOR_READY* event) {
    (void)event;
    CLIPRDR_GENERAL_CAPABILITY_SET general = {CB_CAPSTYPE_GENERAL, CB_CAPSTYPE_GENERAL_LEN,
                                               CB_CAPS_VERSION_2, CB_USE_LONG_FORMAT_NAMES};
    CLIPRDR_CAPABILITIES caps = {0};
    caps.common.msgType = CB_CLIP_CAPS;
    caps.cCapabilitiesSets = 1; caps.capabilitySets = (CLIPRDR_CAPABILITY_SET*)&general;
    UINT rc = clip->ClientCapabilities(clip, &caps);
    return rc == CHANNEL_RC_OK ? announce_text(clip) : rc;
}

static UINT clip_formats(CliprdrClientContext* clip, const CLIPRDR_FORMAT_LIST* list) {
    CLIPRDR_FORMAT_LIST_RESPONSE ack = {0};
    ack.common.msgType = CB_FORMAT_LIST_RESPONSE; ack.common.msgFlags = CB_RESPONSE_OK;
    UINT rc = clip->ClientFormatListResponse(clip, &ack);
    if (rc != CHANNEL_RC_OK) return rc;
    for (UINT32 i = 0; i < list->numFormats; i++) {
        if (list->formats[i].formatId == SIMBA_UNICODETEXT) {
            CLIPRDR_FORMAT_DATA_REQUEST req = {0};
            req.common.msgType = CB_FORMAT_DATA_REQUEST; req.requestedFormatId = SIMBA_UNICODETEXT;
            return clip->ClientFormatDataRequest(clip, &req);
        }
    }
    return CHANNEL_RC_OK;
}

static UINT clip_received(CliprdrClientContext* clip, const CLIPRDR_FORMAT_DATA_RESPONSE* reply) {
    SimbaContext* app = clip->custom;
    if (reply->common.msgFlags == CB_RESPONSE_OK && reply->requestedFormatData &&
        reply->common.dataLen <= SIMBA_CLIP_LIMIT && !(reply->common.dataLen % 2))
        app->write_clip(app->user, reply->requestedFormatData, reply->common.dataLen);
    return CHANNEL_RC_OK;
}

static UINT clip_requested(CliprdrClientContext* clip, const CLIPRDR_FORMAT_DATA_REQUEST* req) {
    SimbaContext* app = clip->custom;
    CLIPRDR_FORMAT_DATA_RESPONSE response = {0};
    response.common.msgType = CB_FORMAT_DATA_RESPONSE; response.common.msgFlags = CB_RESPONSE_FAIL;
    BYTE* value = NULL;
    size_t size = app->read_clip(app->user, NULL, 0);
    if (req->requestedFormatId == SIMBA_UNICODETEXT && size && size <= SIMBA_CLIP_LIMIT) {
        value = malloc(size);
        if (value && app->read_clip(app->user, value, size) == size) {
            response.common.msgFlags = CB_RESPONSE_OK;
            response.common.dataLen = (UINT32)size;
            response.requestedFormatData = value;
        }
    }
    UINT rc = clip->ClientFormatDataResponse(clip, &response);
    free(value);
    return rc;
}

static void channel_connected(void* context, const ChannelConnectedEventArgs* event) {
    SimbaContext* app = context;
    if (strcmp(event->name, CLIPRDR_SVC_CHANNEL_NAME) == 0) {
        EnterCriticalSection(&app->clip_lock);
        CliprdrClientContext* clip = event->pInterface;
        clip->custom = app; clip->MonitorReady = clip_ready;
        clip->ServerFormatList = clip_formats; clip->ServerFormatDataResponse = clip_received;
        clip->ServerFormatDataRequest = clip_requested; app->clip = clip;
        LeaveCriticalSection(&app->clip_lock);
    } else freerdp_client_OnChannelConnectedEventHandler(context, event);
}

static void channel_disconnected(void* context, const ChannelDisconnectedEventArgs* event) {
    SimbaContext* app = context;
    if (strcmp(event->name, CLIPRDR_SVC_CHANNEL_NAME) == 0) {
        EnterCriticalSection(&app->clip_lock);
        app->clip = NULL;
        LeaveCriticalSection(&app->clip_lock);
    } else freerdp_client_OnChannelDisconnectedEventHandler(context, event);
}
