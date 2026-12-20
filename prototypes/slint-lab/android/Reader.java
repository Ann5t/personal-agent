package lab.pa;

import android.app.Activity;
import android.content.*;
import android.graphics.*;
import android.os.Bundle;
import android.os.Build;
import android.view.*;
import android.widget.*;
import java.nio.ByteBuffer;

public class Reader extends Activity {
    static { System.loadLibrary("reading"); }
    private native int[] contentInsets(int[] physical);
    private native boolean frame(ByteBuffer pixels, int w, int h, float density, float sideLeft, float sideRight,boolean fresh);
    private native boolean onFocusPoint(float x,float y);
    private native void input(int type, float x, float y);
    private native String selected();

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        Window window=getWindow();
        int api=Build.VERSION.SDK_INT;
        if(api>=28){
            WindowManager.LayoutParams params=window.getAttributes();
            params.layoutInDisplayCutoutMode=api>=30
                ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            window.setAttributes(params);
        }
        if(api>=30)window.setDecorFitsSystemWindows(false);
        else window.getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE
            |View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN|View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
        if(api>=28)window.setNavigationBarDividerColor(Color.TRANSPARENT);
        if(api>=29){
            window.setStatusBarContrastEnforced(false);
            window.setNavigationBarContrastEnforced(false);
        }
        // The backdrop fills the window. Only the interactive child avoids system UI.
        backdrop=new FrameLayout(this);
        backdrop.addView(new Surface(),new FrameLayout.LayoutParams(-1,-1));
        backdrop.setOnApplyWindowInsetsListener((view,insets)->{
            int[] raw=new int[31];
            if(api>=30)raw[28]=getWindowManager().getCurrentWindowMetrics().getBounds().height();
            raw[27]=landscape()?2:1;
            raw[26]=Math.round(1000*getResources().getDisplayMetrics().density);
            DisplayCutout cut=api>=28 ? insets.getDisplayCutout() : null;
            if(api>=30){
                int mask=WindowInsets.Type.navigationBars()|WindowInsets.Type.captionBar();
                if(!landscape())mask|=WindowInsets.Type.statusBars();
                put(raw,0,insets.getInsets(mask));
                if(cut!=null)put(raw,8,cut.getWaterfallInsets());
                if(chat())put(raw,12,insets.getInsets(WindowInsets.Type.ime()));
            }else{
                raw[0]=insets.getSystemWindowInsetLeft();
                raw[1]=insets.getSystemWindowInsetTop();
                raw[2]=insets.getSystemWindowInsetRight();
                raw[3]=insets.getSystemWindowInsetBottom();
            }
            if(cut!=null){
                raw[4]=cut.getSafeInsetLeft();
                raw[5]=cut.getSafeInsetTop();
                raw[6]=cut.getSafeInsetRight();
                raw[7]=cut.getSafeInsetBottom();
                if(api>=30){
                    raw[24]=cut.getBoundingRectLeft().top;
                    raw[25]=cut.getBoundingRectRight().top;
                    raw[29]=cut.getBoundingRectLeft().bottom;
                    raw[30]=cut.getBoundingRectRight().bottom;
                }
            }
            if(api>=31){
                int[] positions={RoundedCorner.POSITION_TOP_LEFT,RoundedCorner.POSITION_TOP_RIGHT,
                    RoundedCorner.POSITION_BOTTOM_RIGHT,RoundedCorner.POSITION_BOTTOM_LEFT};
                for(int i=0;i<4;i++){
                    RoundedCorner c=insets.getRoundedCorner(positions[i]);
                    raw[20+i]=c==null?0:c.getRadius();
                }
            }
            int[] pad=contentInsets(raw);
            sideLeft=pad[4];sideRight=pad[5];
            view.setPadding(pad[0],pad[1],pad[2],pad[3]);
            backdrop.getChildAt(0).invalidate();
            return insets;
        });
        setContentView(backdrop);
        matchBars(0xfffcfcfa);
        updateSystemBars();
    }

    @Override public void onConfigurationChanged(android.content.res.Configuration config){
        super.onConfigurationChanged(config);
        updateSystemBars();
    }

    private void updateSystemBars(){
        if(Build.VERSION.SDK_INT>=30 && getWindow().getInsetsController()!=null){
            WindowInsetsController bars=getWindow().getInsetsController();
            if(landscape())bars.hide(WindowInsets.Type.statusBars());
            else bars.show(WindowInsets.Type.statusBars());
        }
        backdrop.requestApplyInsets();
    }

    private static void put(int[] raw,int at,android.graphics.Insets insets){
        raw[at]=insets.left;raw[at+1]=insets.top;
        raw[at+2]=insets.right;raw[at+3]=insets.bottom;
    }
    private FrameLayout backdrop;
    private int sideLeft,sideRight;
    private boolean landscape(){
        return getResources().getConfiguration().orientation==android.content.res.Configuration.ORIENTATION_LANDSCAPE;
    }
    private int paper;
    protected final boolean darkPaper(){return Color.luminance(paper)<=0.45f;}
    private void matchBars(int color){
        if(paper==color)return;
        paper=color;
        getWindow().setStatusBarColor(color);
        backdrop.setBackgroundColor(color);
        boolean light=Color.luminance(color)>0.45f;
        if(Build.VERSION.SDK_INT>=30 && getWindow().getInsetsController()!=null){
            int flags=WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                |WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
            getWindow().getInsetsController().setSystemBarsAppearance(light?flags:0,flags);
        }else{
            View decor=getWindow().getDecorView();
            int flags=View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR|View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
            decor.setSystemUiVisibility((decor.getSystemUiVisibility() & ~flags)|(light?flags:0));
        }
    }

    protected void focusInput(float x,float y){input(0,x,y);}
    protected boolean held(View view,float x,float y,float scale){return false;}
    protected boolean chat(){return false;}
    protected void tapped(View view,float x,float y){}
    protected android.view.inputmethod.InputConnection connection(View view,android.view.inputmethod.EditorInfo info){return null;}
    protected boolean key(KeyEvent e){return false;}
    private final class Surface extends View {
        Bitmap bitmap;
        ByteBuffer pixels;
        boolean fresh;
        float scale, x, y, lastX, lastY;
        int gesture;
        final int slop;
        final OverScroller fling;
        VelocityTracker velocity;
        final Runnable hold = () -> {
            if(held(this,x/scale,y/scale,scale)){gesture=5;return;}
            gesture=3;
            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
            send(3,x,y);
        };
        Surface() {
            super(Reader.this);
            if(chat()){setFocusableInTouchMode(true);setDefaultFocusHighlightEnabled(false);}
            slop=ViewConfiguration.get(getContext()).getScaledTouchSlop();
            fling=new OverScroller(getContext());
        }
        @Override protected void onSizeChanged(int w,int h,int oldW,int oldH) {
            if(w<=0 || h<=0)return;
            removeCallbacks(hold);
            fling.forceFinished(true);
            if(velocity!=null){velocity.recycle();velocity=null;}
            if(chat() && gesture==4)send(10,0,0);
            gesture=-1;
            bitmap=Bitmap.createBitmap(w,h,Bitmap.Config.ARGB_8888);
            fresh=true;
            pixels=ByteBuffer.allocateDirect(bitmap.getByteCount());
            postInvalidateDelayed(100); // Drive the delayed Slint alignment after rotation.
            scale=chat()?Math.min(getResources().getDisplayMetrics().density,w/360f):Math.min(getResources().getDisplayMetrics().density,Math.min(w/400f,h/354f));
        }
        void send(int kind,float a,float b) {
            input(kind,a/scale,b/scale);
            invalidate();
        }
        @Override protected void onDraw(Canvas canvas) {
            if(bitmap==null)return;
            if(frame(pixels,getWidth(),getHeight(),scale,sideLeft,sideRight,fresh)){
                fresh=false;
                pixels.rewind();
                bitmap.copyPixelsFromBuffer(pixels);
                // Slint paints the outer corner in the current paper colour.
                matchBars(bitmap.getPixel(0,0));
                postInvalidateOnAnimation();
            }
            canvas.drawBitmap(bitmap,0,0,null);
            afterFrame();
            if(gesture==3)postInvalidateOnAnimation();
            else if(chat())postInvalidateDelayed(40);
        }
        @Override public void computeScroll() {
            if(fling.computeScrollOffset()){
                send(1,0,fling.getCurrY()-lastY);
                lastY=fling.getCurrY();
                postInvalidateOnAnimation();
            }
        }
        @Override public boolean onCheckIsTextEditor(){return chat();}
        @Override public android.view.inputmethod.InputConnection onCreateInputConnection(android.view.inputmethod.EditorInfo info){return connection(this,info);}
        @Override public boolean onKeyDown(int code, KeyEvent e){return key(e)||super.onKeyDown(code,e);}
        @Override public boolean onTouchEvent(MotionEvent e) {
            float a=e.getX(),b=e.getY();
            switch(e.getActionMasked()){
            case MotionEvent.ACTION_DOWN:
                fling.forceFinished(true);
                gesture=onFocusPoint(a/scale,b/scale)?4:0;
                lastX=x=a; lastY=y=b;
                if(gesture==0)postDelayed(hold,ViewConfiguration.getLongPressTimeout());
                velocity=VelocityTracker.obtain();
                velocity.addMovement(e);
                return true;
            case MotionEvent.ACTION_POINTER_DOWN:
                if(chat()){
                    removeCallbacks(hold);
                    if(gesture==3 || gesture==4)send(10,0,0);
                    gesture=-1;
                }
                return true;
            case MotionEvent.ACTION_MOVE:
                if(velocity==null)return true;
                velocity.addMovement(e);
                if(gesture==0 && Math.hypot(a-x,b-y)>slop){
                    removeCallbacks(hold);
                    gesture=Math.abs(a-x)>Math.abs(b-y)?2:1;
                }
                if(gesture==4){if(chat())send(5,a,b);else send(5,a-lastX,0);}
                if(gesture==3)send(4,a,b);
                if(gesture==2)send(2,a-lastX,y);
                if(gesture==1)send(1,0,b-lastY);
                lastX=a; lastY=b;
                return true;
            case MotionEvent.ACTION_UP:
                if(gesture==4){if(chat())send(5,a,b);else send(5,a-lastX,0);}
                if(gesture==0){
                    send(0,a,b);
                    tapped(this,a/scale,b/scale);
                    String value=selected();
                    if(!value.isEmpty()){
                        getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("阅读选区",value));
                        if(Build.VERSION.SDK_INT<33)Toast.makeText(getContext(),"已复制",Toast.LENGTH_SHORT).show();
                    }
                }
                if(gesture==1 && velocity!=null){
                    velocity.computeCurrentVelocity(1000);
                    lastY=0;
                    fling.fling(0,0,0,(int)velocity.getYVelocity(),0,0,-100000,100000);
                    postInvalidateOnAnimation();
                }

                // fall through
            case MotionEvent.ACTION_CANCEL:
                if(gesture==3 || (chat() && gesture==4))send(chat() && e.getActionMasked()==MotionEvent.ACTION_CANCEL?10:6,0,0);
                gesture=-1;
                removeCallbacks(hold);
                if(velocity!=null){velocity.recycle();velocity=null;}
                return true;
            default:return true;
            }
        }
    }
    protected void afterFrame() {}
}
