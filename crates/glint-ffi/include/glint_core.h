#ifndef GLINT_CORE_H
#define GLINT_CORE_H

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
char *glint_engine_search_json(const GlintEngine *engine, const char *query);
void glint_engine_record_use(GlintEngine *engine, const char *item_id);
char *glint_engine_render_snippet(
    const GlintEngine *engine,
    const char *snippet_id,
    const char *clipboard_utf8
);
char *glint_engine_effective_app_dirs_json(
    const GlintEngine *engine,
    const char *defaults_json
);

void glint_string_free(char *ptr);

#ifdef __cplusplus
}
#endif

#endif /* GLINT_CORE_H */
