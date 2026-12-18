// A single ability owns the notification callback. Never retain a JS handle
// on a Rust thread or pass a pointer to borrowed Rust memory across the queue.
#pragma once
#include <pthread.h>
extern int pa_watch_alerts(void (*)(const char *,size_t));
extern int pa_alert_state(const char *,size_t);

static pthread_mutex_t alert_lock = PTHREAD_MUTEX_INITIALIZER;
static napi_threadsafe_function alerts;
static napi_env alert_env;

static void notify_js(napi_env env,napi_value fn,void *context,void *data) {
    (void)context;
    napi_value msg,recv;
    if (env && fn && napi_get_undefined(env,&recv)==napi_ok &&
        napi_create_string_utf8(env,data,NAPI_AUTO_LENGTH,&msg)==napi_ok) {
        napi_call_function(env,recv,fn,1,&msg,NULL);
    }
    free(data);
}
static void enqueue_notice(const char *s,size_t n) {
    if (!s || n==SIZE_MAX) return;
    char *owned=malloc(n+1);
    if (!owned) return;
    memcpy(owned,s,n);
    owned[n]=0;
    pthread_mutex_lock(&alert_lock);
    if (!alerts || napi_call_threadsafe_function(alerts,owned,napi_tsfn_nonblocking)!=napi_ok)
        free(owned);
    pthread_mutex_unlock(&alert_lock);
}
static void detach_alerts(void *owner) {
    pthread_mutex_lock(&alert_lock);
    napi_threadsafe_function old=NULL;
    if (owner==alert_env) {
        old=alerts;
        alerts=NULL;
        alert_env=NULL;
    }
    pthread_mutex_unlock(&alert_lock);
    if (old) {
        pa_watch_alerts(NULL);
        napi_release_threadsafe_function(old,napi_tsfn_abort);
    }
}
static napi_value stop_alerts(napi_env env,napi_callback_info info) {
    (void)info;
    napi_remove_env_cleanup_hook(env,detach_alerts,env);
    detach_alerts(env);
    return number(env,1);
}
static napi_value watch_alerts(napi_env env,napi_callback_info info) {
    size_t count=1;
    napi_value fn,name;
    napi_valuetype type;
    if (napi_get_cb_info(env,info,&count,&fn,NULL,NULL)!=napi_ok || count!=1 ||
        napi_typeof(env,fn,&type)!=napi_ok || type!=napi_function) return invalid(env);
    // The synthetic offline build does not register or request permissions.
    if (!pa_watch_alerts(NULL)) return number(env,0);
    pthread_mutex_lock(&alert_lock);
    int attached=alerts!=NULL;
    pthread_mutex_unlock(&alert_lock);
    if (attached) stop_alerts(env,info);
    napi_threadsafe_function created;
    if (napi_create_string_utf8(env,"pa-alerts",NAPI_AUTO_LENGTH,&name)!=napi_ok ||
        napi_create_threadsafe_function(env,fn,NULL,name,0,1,NULL,NULL,NULL,notify_js,&created)!=napi_ok)
        return number(env,-1);
    if (napi_add_env_cleanup_hook(env,detach_alerts,env)!=napi_ok) {
        napi_release_threadsafe_function(created,napi_tsfn_abort);
        return number(env,-1);
    }
    napi_unref_threadsafe_function(env,created);
    pthread_mutex_lock(&alert_lock);
    alert_env=env;
    alerts=created;
    pthread_mutex_unlock(&alert_lock);
    return number(env,pa_watch_alerts(enqueue_notice));
}
static napi_value alert_state(napi_env env,napi_callback_info info) {
    return string_arg(env,info,pa_alert_state);
}
