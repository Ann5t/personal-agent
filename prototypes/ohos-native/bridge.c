// Window calls run on the ArkUI thread. Background events cross the boundary
// via a thread-safe N-API callback, independently of UI refreshes.
// The Rust client owns the document, gestures, editing, layout and rendering.
#include <napi/native_api.h>
#include <native_window/external_window.h>
#include <native_buffer/native_buffer.h>
#include <stdint.h>
#include <string.h>
#include <stdlib.h>
#include <poll.h>
#include <unistd.h>
#include <math.h>
#include <errno.h>

extern const char *pa_preview(void);
extern int pa_bind(const char *,size_t);
extern int pa_input(int,float,float);
extern int pa_text(const char *,size_t);
extern int pa_delay(void);
extern size_t pa_take_copy(uint8_t *,size_t);
extern int pa_resolve(const int32_t *,size_t,int32_t *,size_t);
extern int pa_surface(uint32_t,uint32_t,uint32_t,float,float,float,void *,size_t,int);

typedef struct {
    OHNativeWindow *window;
    int32_t width, height;
    // The compositor rotates its DMA buffers. Slint needs a stable previous
    // frame for partial rendering. Draw into cached CPU memory and stream it
    // into the display only on a change. Never sample an unmapped buffer.
    uint8_t *pixels;
    int fresh, pending;
} Host;
static _Thread_local Host host;

static napi_value preview(napi_env env, napi_callback_info info) {
    (void)info;
    napi_value name;
    return napi_create_string_utf8(env, pa_preview(), NAPI_AUTO_LENGTH, &name) == napi_ok ? name : NULL;
}
static napi_value number(napi_env env, int value) {
    napi_value n;
    return napi_create_int32(env,value,&n)==napi_ok ? n : NULL;
}
static napi_value invalid(napi_env env) {
    napi_throw_type_error(env,NULL,"Invalid native view arguments");
    return NULL;
}
static int args(napi_env env,napi_callback_info info,double *v,size_t count) {
    napi_value a[5];
    size_t n=count;
    if (count>5 || napi_get_cb_info(env,info,&n,a,NULL,NULL)!=napi_ok || n!=count) return 0;
    for(size_t i=0;i<n;i++)
        if(napi_get_value_double(env,a[i],&v[i])!=napi_ok || !isfinite(v[i])) return 0;
    return 1;
}
static napi_value string_arg(napi_env env,napi_callback_info info,int (*f)(const char *,size_t)) {
    size_t n=1,len=0;
    napi_value arg;
    if(napi_get_cb_info(env,info,&n,&arg,NULL,NULL)!=napi_ok || n!=1 ||
       napi_get_value_string_utf8(env,arg,NULL,0,&len)!=napi_ok || len==SIZE_MAX) return invalid(env);
    char *s=malloc(len+1);
    if(!s) return number(env,-1);
    int result=napi_get_value_string_utf8(env,arg,s,len+1,&len)==napi_ok ? f(s,len) : -1;
    free(s);
    return number(env,result);
}
#include "notices.h"
static napi_value bind_app(napi_env env,napi_callback_info info){return string_arg(env,info,pa_bind);}
static napi_value text(napi_env env,napi_callback_info info){return string_arg(env,info,pa_text);}
static napi_value input(napi_env env,napi_callback_info info){
    double v[3];
    if(!args(env,info,v,3) || v[0]<-1 || v[0]>9) return invalid(env);
    // The compositor can drop its last texture while the app is suspended.
    // Re-submit our retained frame even if Slint reports no dirty pixels.
    if (v[0]==8 && v[1]!=0 && host.window && host.pixels) host.fresh=1;
    return number(env,pa_input((int)v[0],v[1],v[2]));
}
static napi_value delay(napi_env env,napi_callback_info info){
    (void)info;
    return number(env,pa_delay());
}
static napi_value take_copy(napi_env env,napi_callback_info info){
    (void)info;
    size_t len=pa_take_copy(NULL,0);
    char *bytes=malloc(len?len:1);
    if(!bytes)return NULL;
    napi_value value=NULL;
    if(pa_take_copy((uint8_t *)bytes,len)==len) napi_create_string_utf8(env,bytes,len,&value);
    free(bytes);
    return value;
}
static napi_value resolve(napi_env env,napi_callback_info info){
    size_t n=1;
    napi_value a,cell,result;
    uint32_t len=0;
    int32_t raw[31],out[6];
    if(napi_get_cb_info(env,info,&n,&a,NULL,NULL)!=napi_ok || n!=1 ||
       napi_get_array_length(env,a,&len)!=napi_ok || len!=sizeof raw/sizeof *raw) return invalid(env);
    for(uint32_t i=0;i<len;i++)
        if(napi_get_element(env,a,i,&cell)!=napi_ok ||
           napi_get_value_int32(env,cell,&raw[i])!=napi_ok) return invalid(env);
    if(pa_resolve(raw,len,out,sizeof out/sizeof *out))return invalid(env);
    if(napi_create_array_with_length(env,6,&result)!=napi_ok) return NULL;
    for(uint32_t i=0;i<6;i++)
        if(napi_set_element(env,result,i,number(env,out[i]))!=napi_ok) return NULL;
    return result;
}
static void release_window(void){
    if(host.window) OH_NativeWindow_DestroyNativeWindow(host.window);
    free(host.pixels);
    host=(Host){0};
}
static int attach(const char *s,size_t len){
    release_window();
    if(!len) return 0;
    char *end=NULL;
    errno=0;
    uint64_t id=strtoull(s,&end,10);
    if(errno || end!=s+len || !id) return -1;
    if(OH_NativeWindow_CreateNativeWindowFromSurfaceId(id,&host.window)!=0 || !host.window) return -2;
    uint64_t usage=NATIVEBUFFER_USAGE_CPU_READ|NATIVEBUFFER_USAGE_CPU_WRITE|NATIVEBUFFER_USAGE_MEM_DMA;
    if(OH_NativeWindow_NativeWindowHandleOpt(host.window,SET_FORMAT,NATIVEBUFFER_PIXEL_FMT_RGBA_8888) ||
       OH_NativeWindow_NativeWindowHandleOpt(host.window,SET_USAGE,usage) ||
       OH_NativeWindow_NativeWindowSetScalingModeV2(host.window,OH_SCALING_MODE_NO_SCALE_CROP_V2)){
        release_window();
        return -3;
    }
    host.fresh=1;
    return 1;
}
static napi_value connect_surface(napi_env env,napi_callback_info info){
    return string_arg(env,info,attach);
}
static int draw(int w,int h,float scale,float left,float right){
    OHNativeWindow *window=host.window;
    if(!window) return -1;
    if(host.width!=w || host.height!=h){
        if(OH_NativeWindow_NativeWindowHandleOpt(window,SET_BUFFER_GEOMETRY,w,h))return -4;
        if((size_t)h>SIZE_MAX/4/(size_t)w)return -4;
        uint8_t *pixels=realloc(host.pixels, (size_t)w*h*4);
        if(!pixels)return -4;
        host.pixels=pixels;
        host.width=w;host.height=h;host.fresh=1;
    }
    int paint=pa_surface(w,h,w,scale,left,right,host.pixels,(size_t)w*h*4,host.fresh);
    if(paint<0)return paint;
    if(!paint && !host.pending)return 0;
    host.fresh=0;
    host.pending=1;
    OHNativeWindowBuffer *buffer=NULL;
    int fence=-1;
    int rc=OH_NativeWindow_NativeWindowRequestBuffer(window,&buffer,&fence);
    if(rc || !buffer){
        if(fence>=0)close(fence);
        return -5;
    }
    int result=-6;
    if(fence>=0){
        struct pollfd p={.fd=fence,.events=POLLIN};
        int ready=poll(&p,1,0);
        close(fence);
        // Do not block input waiting for the previous consumer. Retry at next vsync.
        if(ready!=1 || !(p.revents&POLLIN)){result=2;goto cancel;}
    }
    OH_NativeBuffer *native=NULL;
    if(OH_NativeBuffer_FromNativeWindowBuffer(buffer,&native) || !native)goto cancel;
    OH_NativeBuffer_Config cfg={0};
    OH_NativeBuffer_GetConfig(native,&cfg);
    BufferHandle *handle=OH_NativeWindow_GetBufferHandleFromNative(buffer);
    result=-7;
    if(!handle || cfg.width!=w || cfg.height!=h || cfg.format!=NATIVEBUFFER_PIXEL_FMT_RGBA_8888 ||
       cfg.stride<=0 || cfg.stride%4 || cfg.stride/4<w || handle->size<=0 ||
       (int64_t)cfg.stride*h>handle->size)goto cancel;
    void *addr=NULL;
    result=-8;
    if(OH_NativeBuffer_Map(native,&addr))goto cancel;
    const size_t row=(size_t)w*4;
    if(addr){
        if((size_t)cfg.stride==row)memcpy(addr,host.pixels,row*h);
        else for(int y=0;y<h;y++)memcpy((uint8_t *)addr+(size_t)y*cfg.stride,host.pixels+(size_t)y*row,row);
    }
    if(OH_NativeBuffer_Unmap(native) || !addr){result=-9;goto cancel;}
    if(OH_NativeWindow_NativeWindowFlushBuffer(window,buffer,-1,(Region){0})){
        return -10;
    }
    host.pending=0;
    return 1;
cancel:
    OH_NativeWindow_NativeWindowAbortBuffer(window,buffer);
    return result;
}
static napi_value render(napi_env env,napi_callback_info info){
    double v[5];
    if(!args(env,info,v,5) || v[0]<1 || v[1]<1 || v[0]>INT32_MAX || v[1]>INT32_MAX || v[2]<=0)
        return invalid(env);
    return number(env,draw((int)v[0],(int)v[1],v[2],v[3],v[4]));
}
extern int32_t pa_paper(void);
static napi_value paper(napi_env env,napi_callback_info info){
    (void)info;
    return number(env,pa_paper());
}
static napi_value diagnostics(napi_env env,napi_callback_info info){
    (void)info;
#ifdef PA_GEOMETRY_SAMPLE
    return number(env,1);
#else
    return number(env,0);
#endif
}
// Opt-in in the offline test bundle only. Copy the lab's own Slint pixels,
// never a screen capture, notification, IME or any other application's surface.
static napi_value sample(napi_env env,napi_callback_info info){
    (void)info;
    napi_value result;
#ifdef PA_GEOMETRY_SAMPLE
    if(host.pixels && !host.pending && !host.fresh){
        size_t size=(size_t)host.width*host.height*4;
        void *pixels=NULL;
        if(napi_create_arraybuffer(env,size,&pixels,&result)!=napi_ok)return NULL;
        memcpy(pixels,host.pixels,size);
        return result;
    }
#endif
    napi_get_undefined(env,&result);
    return result;
}

static napi_value init(napi_env env,napi_value exports){
    napi_property_descriptor desc[]={
        {"paper",NULL,paper,NULL,NULL,NULL,napi_default,NULL},
        {"diagnostics",NULL,diagnostics,NULL,NULL,NULL,napi_default,NULL},
        {"sample",NULL,sample,NULL,NULL,NULL,napi_default,NULL},
        {"watchAlerts",NULL,watch_alerts,NULL,NULL,NULL,napi_default,NULL},
        {"stopAlerts",NULL,stop_alerts,NULL,NULL,NULL,napi_default,NULL},
        {"alertState",NULL,alert_state,NULL,NULL,NULL,napi_default,NULL},
        {"preview",NULL,preview,NULL,NULL,NULL,napi_default,NULL},
        {"bindApp",NULL,bind_app,NULL,NULL,NULL,napi_default,NULL},
        {"surface",NULL,connect_surface,NULL,NULL,NULL,napi_default,NULL},
        {"resolve",NULL,resolve,NULL,NULL,NULL,napi_default,NULL},
        {"render",NULL,render,NULL,NULL,NULL,napi_default,NULL},
        {"input",NULL,input,NULL,NULL,NULL,napi_default,NULL},
        {"takeCopy",NULL,take_copy,NULL,NULL,NULL,napi_default,NULL},
        {"text",NULL,text,NULL,NULL,NULL,napi_default,NULL},
        {"delay",NULL,delay,NULL,NULL,NULL,napi_default,NULL}};
    if(napi_define_properties(env,exports,sizeof(desc)/sizeof(desc[0]),desc)!=napi_ok)return NULL;
    return exports;
}
static napi_module module={.nm_version=1,.nm_register_func=init,.nm_modname="pachat"};
__attribute__((constructor)) static void register_module(void){napi_module_register(&module);}
