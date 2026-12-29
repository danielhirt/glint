#ifndef GLINT_CORE_H
#define GLINT_CORE_H

#include <stdbool.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct GlintEngine GlintEngine;

GlintEngine *glint_engine_new(void);
void glint_engine_free(GlintEngine *engine);

char *glint_engine_get_config_json(const GlintEngine *engine);
char *glint_engine_reload_if_changed_json(GlintEngine *engine);
char *glint_engine_force_reload_json(GlintEngine *engine);
void glint_engine_set_apps_json(GlintEngine *engine, const char *apps_json);
void glint_engine_set_running_apps_json(GlintEngine *engine, const char *payload_json);
void glint_engine_set_supported_actions_json(GlintEngine *engine, const char *keys_json);
char *glint_engine_builtin_action_keys_json(const GlintEngine *engine);
void glint_engine_record_activation(GlintEngine *engine, const char *app_id);
void glint_engine_set_frontmost_app(GlintEngine *engine, const char *app_id);
char *glint_engine_search_json(const GlintEngine *engine, const char *query);
char *glint_engine_rank_files_json(
    const GlintEngine *engine,
    const char *query,
    const char *files_json
);
void glint_engine_record_use(GlintEngine *engine, const char *item_id);
void glint_engine_record_use_with_query(
    GlintEngine *engine,
    const char *item_id,
    const char *query
);
void glint_engine_flush_frecency(GlintEngine *engine);
bool glint_engine_snippet_uses_clipboard(
    const GlintEngine *engine,
    const char *snippet_id
);
char *glint_engine_render_snippet(
    const GlintEngine *engine,
    const char *snippet_id,
    const char *clipboard_utf8
);
char *glint_engine_get_snippet_json(
    const GlintEngine *engine,
    const char *snippet_id
);
char *glint_engine_create_snippet_json(
    GlintEngine *engine,
    const char *payload_json
);
char *glint_engine_update_snippet_json(
    GlintEngine *engine,
    const char *snippet_id,
    const char *payload_json
);
char *glint_engine_delete_snippet_json(
    GlintEngine *engine,
    const char *snippet_id
);
char *glint_engine_effective_app_dirs_json(
    const GlintEngine *engine,
    const char *defaults_json
);
char *glint_engine_effective_file_search_dirs_json(const GlintEngine *engine);

void glint_string_free(char *ptr);

#ifdef __cplusplus
}
#endif

#endif /* GLINT_CORE_H */
