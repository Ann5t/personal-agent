package lab.pa;

import android.os.Bundle;
import android.media.*;
import android.content.Intent;
import android.view.*;
import android.view.inputmethod.*;
import android.text.InputType;

public final class ChatActivity extends Reader {
    private native boolean navigateBack();
    private native boolean projectDrop(int phase);
    private boolean projectDrag(View view, DragEvent event) {
        switch(event.getAction()) {
            case DragEvent.ACTION_DRAG_STARTED:
                return event.getClipDescription()!=null && projectDrop(0);
            case DragEvent.ACTION_DRAG_ENDED:
                projectDrop(2);
                view.invalidate();
                return true;
            case DragEvent.ACTION_DROP:
                android.content.ClipData data=event.getClipData();
                if(data==null || data.getItemCount()!=1)return false;
                android.net.Uri uri=data.getItemAt(0).getUri();
                if(uri==null || !"content".equals(uri.getScheme()))return false;
                DragAndDropPermissions permission=requestDragAndDropPermissions(event);
                if(!projectDrop(1)){
                    if(permission!=null)permission.release();
                    return false;
                }
                new Thread(()->{
                    try{stageDocument(uri);}
                    finally{if(permission!=null)permission.release();}
                }).start();
                return true;
            default:return true;
        }
    }
    @Override public void onBackPressed(){
        if (!navigateBack()) super.onBackPressed();
        else getWindow().getDecorView().invalidate();
    }
    private native void bind(String dir,boolean camera);
    private native void manualPair();
    private native int editing(float x,float y);
    private static final int CODE = 2, ADDRESS = 3, LOCATION = 4, SEGMENT = 5;
    private int keyboard = 1;
    private native void typeText(String text);
    // Slint can move focus on a digit, paste, Next or Backspace. Keep the
    // numeric IME open between segments and mask only the actual code.
    private void forwardText(String text){
        typeText(text);
        if(keyboard!=ADDRESS && keyboard!=SEGMENT && keyboard!=CODE)return;
        int next=editing(-1,-1);
        View view=getCurrentFocus();
        if(view!=null && next!=0 && next!=keyboard){
            showEditor(view,getSystemService(InputMethodManager.class),next);
        }
    }
    private native boolean composeDraft(String text,boolean commit,boolean continuing);
    private BaseInputConnection currentInput;
    private long createdInput, firstValidInput;
    private void restartEditor(View view,InputMethodManager ime){
        currentInput=null;
        firstValidInput=createdInput+1;
        ime.restartInput(view);
    }
    // Some keyboards finish a word only after the IME is hidden. Let Slint
    // receive the last visible word before it handles Send or changes focus.
    private void finishWord(boolean restart){
        BaseInputConnection input=currentInput;
        if(input==null || input.getEditable().length()==0)return;
        input.finishComposingText();
        if(restart){
            View view=getCurrentFocus();
            if(view!=null){
                // Ignore delayed commits for the word we just finalized.
                restartEditor(view,getSystemService(InputMethodManager.class));
            }
        }
    }
    @Override public boolean dispatchTouchEvent(MotionEvent event){
        if(event.getActionMasked()==MotionEvent.ACTION_DOWN)finishWord(true);
        return super.dispatchTouchEvent(event);
    }
    private native void routeChanged();
    private final android.net.ConnectivityManager.NetworkCallback route=new android.net.ConnectivityManager.NetworkCallback(){
        private android.net.Network network;
        @Override public void onAvailable(android.net.Network next){
            // A null previous route also means connectivity just returned.
            if(next.equals(network))return;
            network=next;
            routeChanged();
        }
        @Override public void onLost(android.net.Network old){
            if(old.equals(network)){network=null;routeChanged();}
        }
    };
    private native void systemTheme(boolean dark);
    private void applyTheme(android.content.res.Configuration config){
        int mode=config.uiMode & android.content.res.Configuration.UI_MODE_NIGHT_MASK;
        if(mode!=android.content.res.Configuration.UI_MODE_NIGHT_UNDEFINED)
            systemTheme(mode==android.content.res.Configuration.UI_MODE_NIGHT_YES);
    }
    @Override public void onConfigurationChanged(android.content.res.Configuration config){
        // The Android IME may commit its current word on rotation. The
        // editor is unchanged, so keep that same input connection alive.
        super.onConfigurationChanged(config);
        applyTheme(config);
    }
    // A device can advertise FEATURE_CAMERA_ANY while exposing no cameras to this scanner.
    // Query the same API as scan() without opening a camera or requesting permission.
    private static boolean hasScanCamera(){
        try{return android.hardware.Camera.getNumberOfCameras()>0;}
        catch(RuntimeException unavailable){return false;}
    }
    @Override public void onCreate(Bundle state){
        // NativeActivity starts the client. Restore the posted route before its first attach.
        Alerts.restore(this);
        super.onCreate(state);
        applyTheme(getResources().getConfiguration());
        Alerts.route(this,getIntent());
        getWindow().getDecorView().setOnDragListener(this::projectDrag);
        bind(new java.io.File(getFilesDir(),"direct").getAbsolutePath(),hasScanCamera());
        try{getSystemService(android.net.ConnectivityManager.class).registerDefaultNetworkCallback(route);}
        catch(RuntimeException ignored){}
    }
    @Override protected void onNewIntent(Intent intent){
        finishWord(true);super.onNewIntent(intent);setIntent(intent);Alerts.route(this,intent);
    }
    @Override public void onResume(){super.onResume();Alerts.refresh(this);}
    @Override public void onPause(){finishWord(true);if(scanner!=null)scanner.dismiss();Alerts.visibility(this,false);super.onPause();}
    @Override public void onRequestPermissionsResult(int id,String[] keys,int[] result){
        super.onRequestPermissionsResult(id,keys,result);
        if(id==731){
            if(checkSelfPermission(android.Manifest.permission.CAMERA)==android.content.pm.PackageManager.PERMISSION_GRANTED)scan();
            else if(shouldShowRequestPermissionRationale(android.Manifest.permission.CAMERA)) useCode("未开启相机，可直接输入连接码");
            else if(!isFinishing()&&!isDestroyed()) {
                new android.app.AlertDialog.Builder(this)
                    .setTitle("无法使用相机")
                    .setMessage("可以直接输入连接码。若要扫码，请在系统设置中允许使用相机。")
                    .setPositiveButton("输入连接码",(d,which)->useCode(null))
                    .setNegativeButton("去设置",(d,which)->{
                        try {startActivity(new Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                android.net.Uri.parse("package:"+getPackageName())));}
                        catch(RuntimeException failed){useCode("未能打开系统设置，可输入连接码");}
                    }).show();
            }
            return;
        }
        Alerts.permission(this,id,result.length>0 && result[0]==android.content.pm.PackageManager.PERMISSION_GRANTED);
    }
    @Override public void onDestroy(){
        if(exportFile!=null){dropExport();exportStatus(printRequest,0);}
        try{getSystemService(android.net.ConnectivityManager.class).unregisterNetworkCallback(route);}
        catch(RuntimeException ignored){}
        super.onDestroy();
    }
    @Override protected boolean chat(){return true;}
    @Override protected void tapped(View view,float x,float y){
        InputMethodManager ime=getSystemService(InputMethodManager.class);
        int next=editing(x,y);
        if(next==0){
            ime.hideSoftInputFromWindow(view.getWindowToken(),0);
            return;
        }
        view.requestFocus();
        showEditor(view,ime,next);
    }
    private void showEditor(View view,InputMethodManager ime,int next){
        if(next!=keyboard){
            keyboard=next;
            restartEditor(view,ime);
        }
        ime.showSoftInput(view,InputMethodManager.SHOW_IMPLICIT);
    }
    // Only read on an explicit paste, never on focus or long press. The
    // mobile surface has no native EditText for Android's default action.
    private boolean pasteText(){
        android.content.ClipData data=getSystemService(android.content.ClipboardManager.class).getPrimaryClip();
        if(data==null || data.getItemCount()==0 || data.getItemAt(0).getText()==null){
            android.widget.Toast.makeText(this,"剪贴板中没有文字",android.widget.Toast.LENGTH_SHORT).show();
            return false;
        }
        finishWord(true);
        forwardText(data.getItemAt(0).getText().toString());
        getWindow().getDecorView().invalidate();
        return true;
    }
    @Override public boolean dispatchKeyEvent(KeyEvent e){
        if(e.getKeyCode()==KeyEvent.KEYCODE_PASTE ||
           (e.getKeyCode()==KeyEvent.KEYCODE_V && e.isCtrlPressed() && !e.isAltPressed())){
            if(e.getAction()==KeyEvent.ACTION_DOWN && e.getRepeatCount()==0 && hasWindowFocus())pasteText();
            return true;
        }
        return super.dispatchKeyEvent(e);
    }
    @Override protected boolean held(View view,float x,float y,float scale){
        int next=editing(x,y);
        if(next==0)return false;
        focusInput(x,y);
        int[] origin=new int[2];
        view.getLocationInWindow(origin);
        int width=Math.round(78*scale),height=Math.round(44*scale);
        android.widget.TextView paste=new android.widget.TextView(this);
        paste.setText("粘贴");
        paste.setGravity(Gravity.CENTER);
        paste.setTextSize(14);
        paste.setTextColor(darkPaper()?0xfff4f6f5:0xff202524);
        android.graphics.drawable.GradientDrawable card=new android.graphics.drawable.GradientDrawable();
        card.setColor(darkPaper()?0xff2b3130:0xfffdfdfc);
        card.setCornerRadius(14*scale);
        card.setStroke(Math.max(1,Math.round(scale*.6f)),darkPaper()?0xff505655:0xffd8dfdc);
        android.graphics.drawable.GradientDrawable mask=new android.graphics.drawable.GradientDrawable();
        mask.setColor(android.graphics.Color.WHITE);
        mask.setCornerRadius(14*scale);
        paste.setBackground(new android.graphics.drawable.RippleDrawable(
            android.content.res.ColorStateList.valueOf(0x24799791),null,mask));
        android.widget.PopupWindow menu=new android.widget.PopupWindow(paste,width,height,false);
        menu.setBackgroundDrawable(card);
        menu.setElevation(5*scale);
        menu.setOutsideTouchable(true);
        paste.setOnClickListener(button->{
            menu.dismiss();
            view.requestFocus();
            showEditor(view,getSystemService(InputMethodManager.class),next);
            pasteText();
        });
        // Use Slint's hit regions, including wrapped drafts and the short
        // landscape form. Do not lay the action on the lines being edited.
        float top=y, bottom=y;
        while(top>0 && editing(x,top-1)==next)top--;
        int gap=Math.round(6*scale);
        int above=Math.round(top*scale)-gap-height;
        int pos=above;
        if(above<gap){
            while(bottom*scale<view.getHeight() && editing(x,bottom+1)==next)bottom++;
            pos=Math.round(bottom*scale)+gap;
            if(pos+height>view.getHeight() && top>view.getHeight()/scale-bottom)pos=above;
        }
        int left=Math.max(gap,Math.min(view.getWidth()-width-gap,Math.round(x*scale)-width/2));
        menu.showAtLocation(view,Gravity.TOP|Gravity.START,origin[0]+left,
            origin[1]+Math.max(0,Math.min(view.getHeight()-height,pos)));
        return true;
    }
    private native boolean moveCursor(int code);
    @Override protected boolean key(KeyEvent e){
        if(!KeyEvent.isModifierKey(e.getKeyCode()))finishWord(true);
        if(e.hasNoModifiers()){
            switch(e.getKeyCode()){
                case KeyEvent.KEYCODE_DPAD_LEFT: case KeyEvent.KEYCODE_DPAD_RIGHT:
                case KeyEvent.KEYCODE_DPAD_UP: case KeyEvent.KEYCODE_DPAD_DOWN:
                case KeyEvent.KEYCODE_MOVE_HOME: case KeyEvent.KEYCODE_MOVE_END:
                    return moveCursor(e.getKeyCode());
            }
        }
        if(e.getKeyCode()==KeyEvent.KEYCODE_DEL)forwardText("\b");
        else if(e.getKeyCode()==KeyEvent.KEYCODE_ENTER)forwardText("\n");
        else if(e.getUnicodeChar()>0)forwardText(new String(Character.toChars(e.getUnicodeChar())));
        else return false;
        return true;
    }
    @Override protected InputConnection connection(View view,EditorInfo info){
        info.inputType=keyboard==CODE ? InputType.TYPE_CLASS_NUMBER|InputType.TYPE_NUMBER_VARIATION_PASSWORD
            : keyboard==LOCATION || keyboard==SEGMENT ? InputType.TYPE_CLASS_NUMBER
            : keyboard==ADDRESS ? InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_URI
            : InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_MULTI_LINE;
        info.imeOptions=EditorInfo.IME_FLAG_NO_EXTRACT_UI | (keyboard==ADDRESS || keyboard==SEGMENT ? EditorInfo.IME_ACTION_NEXT
            : (keyboard==CODE || keyboard==LOCATION) ? EditorInfo.IME_ACTION_DONE : EditorInfo.IME_ACTION_NONE);
        if(keyboard==CODE)info.imeOptions|=EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
        // A keyboard switch can create a spare connection *after* the one
        // Android actually serves. Creation alone must not steal input.
        final long order=++createdInput;
        return new BaseInputConnection(view,true){
            private boolean previewing,closed;
            private boolean activate(){
                if(closed || order<firstValidInput)return false;
                if(this!=currentInput){
                    finishWord(false);
                    firstValidInput=order;
                    currentInput=this;
                }
                return true;
            }
            @Override public void closeConnection(){
                super.closeConnection();
                closed=true;
                if(this==currentInput)currentInput=null;
            }
            private void preview(){
                String word=getEditable().toString();
                previewing=keyboard==1 && composeDraft(word,false,previewing) && !word.isEmpty();
                view.invalidate();
            }
            private void commit(String word){
                boolean inDraft=previewing;
                previewing=false;
                BaseInputConnection.removeComposingSpans(getEditable());
                getEditable().clear();
                if(inDraft)composeDraft(word,true,true);
                else if(!word.isEmpty())forwardText(word);
                view.invalidate();
            }
            @Override public boolean setComposingText(CharSequence text,int cursor){
                if(!activate() || !super.setComposingText(text,cursor))return false;
                preview();
                return true;
            }
            @Override public boolean performContextMenuAction(int id){
                if(id==android.R.id.paste || id==android.R.id.pasteAsPlainText)return activate() && pasteText();
                return super.performContextMenuAction(id);
            }
            @Override public boolean performEditorAction(int action){
                if(!activate())return false;
                finishComposingText();
                if((keyboard==ADDRESS || keyboard==SEGMENT) && action==EditorInfo.IME_ACTION_NEXT){
                    forwardText("\n");
                    return true;
                }
                if((keyboard==CODE || keyboard==LOCATION) && action==EditorInfo.IME_ACTION_DONE){
                    typeText("\n");
                    getSystemService(InputMethodManager.class).hideSoftInputFromWindow(view.getWindowToken(),0);
                    return true;
                }
                return super.performEditorAction(action);
            }
            @Override public boolean commitText(CharSequence text,int cursor){
                if(!activate())return false;
                commit(text.toString());
                return true;
            }
            @Override public boolean finishComposingText(){
                if(this!=currentInput)return false;
                if(previewing || getEditable().length()!=0)commit(getEditable().toString());
                return true;
            }
            @Override public boolean deleteSurroundingText(int before,int after){
                if(!activate())return false;
                if(getEditable().length()!=0){
                    boolean result=super.deleteSurroundingText(before,after);
                    preview();
                    return result;
                }
                for(int i=0;i<before;i++)forwardText("\b");
                return after==0;
            }
        };
    }

    private native long action();
    private native String saveName();
    private native int saveRequest();
    private native int saveFd();
    private native void printSaved(int request,int status);
    private android.os.ParcelFileDescriptor exportFile;
    private int printRequest;
    private int exportCode;
    private static int nextExportCode=1024;
    private void dropExport(){
        if(exportFile!=null){try{exportFile.close();}catch(java.io.IOException ignored){}exportFile=null;}
    }
    private void exportStatus(int request,int status){
        if(request!=0){printSaved(request,status);return;}
        if(!isDestroyed())android.widget.Toast.makeText(this,status==1?"文件已保存":
            status==0?"已取消保存":"未能保存文件，请重试",android.widget.Toast.LENGTH_SHORT).show();
    }
    private native String ticket();
    private native void ticketSaved(int result);
    private android.app.Dialog scanner;
    private native String decodeQr(byte[] image,int width,int height);
    private void useCode(String reason){
        manualPair();
        getWindow().getDecorView().invalidate();
        if(reason!=null)android.widget.Toast.makeText(this,reason,android.widget.Toast.LENGTH_LONG).show();
    }
    private void scan(){
        android.app.Dialog dialog=new android.app.Dialog(this,android.R.style.Theme_Material_NoActionBar_Fullscreen);
        scanner=dialog;
        android.widget.LinearLayout box=new android.widget.LinearLayout(this);
        box.setOrientation(android.widget.LinearLayout.VERTICAL);
        SurfaceView view=new SurfaceView(this);
        box.addView(view,new android.widget.LinearLayout.LayoutParams(-1,0,1));
        android.widget.Button cancel=new android.widget.Button(this);
        cancel.setText("对准连接二维码  ·  取消");
        cancel.setOnClickListener(v->dialog.dismiss());
        box.addView(cancel);
        android.hardware.Camera[] camera={null};
        java.util.concurrent.ExecutorService pool=java.util.concurrent.Executors.newSingleThreadExecutor();
        dialog.setOnDismissListener(d->{
            scanner=null;
            if(camera[0]!=null){camera[0].setPreviewCallback(null);camera[0].release();camera[0]=null;}
            pool.shutdown();
        });
        view.getHolder().addCallback(new SurfaceHolder.Callback(){
            public void surfaceDestroyed(SurfaceHolder h){dialog.dismiss();}
            public void surfaceChanged(SurfaceHolder h,int f,int w,int height){}
            public void surfaceCreated(SurfaceHolder h){
                try{
                    android.hardware.Camera.CameraInfo info=new android.hardware.Camera.CameraInfo();
                    int cameraId=0;
                    for(int i=0;i<android.hardware.Camera.getNumberOfCameras();i++){
                        android.hardware.Camera.getCameraInfo(i,info);
                        if(info.facing==android.hardware.Camera.CameraInfo.CAMERA_FACING_BACK){cameraId=i;break;}
                    }
                    android.hardware.Camera.getCameraInfo(cameraId,info);
                    android.hardware.Camera cam=android.hardware.Camera.open(cameraId);
                    camera[0]=cam;
                    android.hardware.Camera.Parameters p=cam.getParameters();
                    android.hardware.Camera.Size best=java.util.Collections.min(p.getSupportedPreviewSizes(),
                        java.util.Comparator.comparingInt(s->Math.abs(s.width-960)));
                    p.setPreviewSize(best.width,best.height);
                    p.setPreviewFormat(android.graphics.ImageFormat.NV21);
                    if(p.getSupportedFocusModes()!=null&&p.getSupportedFocusModes().contains("continuous-picture"))p.setFocusMode("continuous-picture");
                    cam.setParameters(p);
                    int rotation=90*getWindowManager().getDefaultDisplay().getRotation();
                    cam.setDisplayOrientation(info.facing==android.hardware.Camera.CameraInfo.CAMERA_FACING_FRONT
                        ? (720-info.orientation-rotation)%360 : (info.orientation+360-rotation)%360);
                    cam.setPreviewDisplay(h);
                    cam.setPreviewCallback(new android.hardware.Camera.PreviewCallback(){
                        long next;
                        public void onPreviewFrame(byte[] data,android.hardware.Camera c){
                            long now=android.os.SystemClock.elapsedRealtime();
                            if(data==null||now<next||pool.isShutdown())return;
                            next=Long.MAX_VALUE;
                            pool.execute(()->{
                                String ticket=decodeQr(data,best.width,best.height);
                                runOnUiThread(()->{
                                    if(!dialog.isShowing())return;
                                    if(ticket!=null){dialog.dismiss();importFile(ticket);getWindow().getDecorView().invalidate();}
                                    else next=android.os.SystemClock.elapsedRealtime()+100;
                                });
                            });
                        }
                    });
                    cam.startPreview();
                }catch(Exception error){
                    dialog.dismiss();
                    useCode("相机不可用，请输入连接码");
                }
            }
        });
        dialog.setContentView(box);dialog.show();
    }
    private String inviteFile;
    private native String takeUrl();
    private native byte[] samples();
    private native void finished(long request, boolean success);
    private native void document(String path,String name);
    private native void importFile(String line);
    private AudioTrack active;
    private long request;
    private void releaseTrack(){
        if(active!=null){
            active.release();
            active=null;
        }
    }
    @Override protected void onStop(){
        releaseTrack();
        finished(request,true);
        super.onStop();
    }
    @Override protected void afterFrame(){
        long id=action();
        if(id==0)return;
        if(id==-7){
            if(checkSelfPermission(android.Manifest.permission.CAMERA)==android.content.pm.PackageManager.PERMISSION_GRANTED)scan();
            else try {requestPermissions(new String[]{android.Manifest.permission.CAMERA},731);}
            catch(RuntimeException failed){useCode("无法使用相机，请输入连接码");}
            return;
        }
        if(id==-6){
            if(exportFile!=null)return;
            String name=saveName();
            printRequest=saveRequest();
            int fd=saveFd();
            if(fd<0){exportStatus(printRequest,-1);return;}
            exportFile=android.os.ParcelFileDescriptor.adoptFd(fd);
            // Late activity results must never consume a new file descriptor.
            exportCode=nextExportCode++;
            if(nextExportCode>65535)nextExportCode=1024;
            try{
                startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                    .setType(Export.mimeType(printRequest)).putExtra(Intent.EXTRA_TITLE,name),exportCode);
            }catch(RuntimeException e){dropExport();exportStatus(printRequest,-1);}
            return;
        }
        if(id==-8){Alerts.firstConnection(this);return;}
        if(id==-5){Alerts.toggle(this);return;}
        if(id==-4){
            inviteFile=ticket();
            try{
                startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                    .setType(Export.mimeType(0)).putExtra(Intent.EXTRA_TITLE,"PersonalAgent.pa1"),33);
            }catch(RuntimeException failed){inviteFile=null;ticketSaved(-1);}
            return;
        }
        if(id==-3){
            android.net.Uri uri=android.net.Uri.parse(takeUrl());
            if("https".equals(uri.getScheme()) && uri.getHost()!=null && uri.getUserInfo()==null){
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW,uri).addCategory(Intent.CATEGORY_BROWSABLE));
                } catch(android.content.ActivityNotFoundException | SecurityException e){
                    android.widget.Toast.makeText(this,"未能打开系统浏览器",android.widget.Toast.LENGTH_SHORT).show();
                }
            }
            return;
        }
        if(id==-1 || id==-2){
            Intent open=new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*").addCategory(Intent.CATEGORY_OPENABLE);
            try{startActivityForResult(open,id==-2?32:31);}
            catch(android.content.ActivityNotFoundException e){if(id==-2)document("","error");else importFile("");}
            return;
        }
        releaseTrack();
        request=id;
        byte[] pcm=samples();
        if(pcm==null)return;
        try{
            active=new AudioTrack.Builder()
                .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .setAudioFormat(new AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setSampleRate(16000).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
                .setTransferMode(AudioTrack.MODE_STATIC).setBufferSizeInBytes(pcm.length).build();
            if(active.write(pcm,0,pcm.length)!=pcm.length)throw new IllegalStateException();
            active.setPlaybackPositionUpdateListener(new AudioTrack.OnPlaybackPositionUpdateListener(){
                public void onMarkerReached(AudioTrack track){
                    if(active==track){releaseTrack();finished(id,true);}
                }
                public void onPeriodicNotification(AudioTrack track){}
            });
            if(active.setNotificationMarkerPosition(pcm.length/2-1)!=AudioTrack.SUCCESS)throw new IllegalStateException();
            active.play();
        }catch(RuntimeException e){releaseTrack();finished(id,false);}
    }
    // Providers may return a pipe. Stage once for hashing and resumable random reads.
    private void stageDocument(android.net.Uri uri){
        java.io.File tmp=null;
        try{
            String name="document";
            String column=android.provider.OpenableColumns.DISPLAY_NAME;
            try(android.database.Cursor c=getContentResolver().query(uri,new String[]{column},null,null,null)){
                if(c!=null && c.moveToFirst() && !c.isNull(0))name=c.getString(0);
            }
            String label=name.replaceAll("[/\\\\\\p{Cntrl}]","_").trim();
            if(label.isEmpty() || label.equals(".") || label.equals(".."))throw new java.io.IOException();
            tmp=java.io.File.createTempFile("pa-upload-", ".tmp",getCacheDir());
            try(java.io.InputStream in=getContentResolver().openInputStream(uri);
                java.io.OutputStream out=new java.io.FileOutputStream(tmp)){
                byte[] buf=new byte[65536];
                int n;
                while((n=in.read(buf))!=-1)out.write(buf,0,n);
            }
            java.io.File staged=tmp;
            runOnUiThread(()->{
                try{if(!isDestroyed())document(staged.getPath(),label);}
                finally{staged.delete();}
            });
        }catch(Exception e){
            if(tmp!=null)tmp.delete();
            runOnUiThread(()->{if(!isDestroyed())document("","error");});
        }
    }
    @Override protected void onActivityResult(int code,int result,Intent data){
        super.onActivityResult(code,result,data);
        if(code==exportCode && exportFile!=null){
            final int request=printRequest;
            if(result==RESULT_CANCELED){
                dropExport();
                exportStatus(request,0);
                return;
            }
            android.net.Uri uri=data==null?null:data.getData();
            if(result!=RESULT_OK||uri==null||!"content".equals(uri.getScheme())){
                dropExport();exportStatus(request,-1);return;
            }
            android.os.ParcelFileDescriptor source=exportFile;
            exportFile=null;
            if(request!=0)printSaved(request,2);
            try{
                new Thread(()->{
                    boolean ok=Export.copy(new android.os.ParcelFileDescriptor.AutoCloseInputStream(source),
                        ()->getContentResolver().openOutputStream(uri,"wt"));
                    runOnUiThread(()->exportStatus(request,ok?1:-1));
                }).start();
            }catch(RuntimeException failed){
                try{source.close();}catch(java.io.IOException ignored){}
                exportStatus(request,-1);
            }
            return;
        }
        if(code==33){
            String oneTime=inviteFile;
            inviteFile=null;
            if(result!=RESULT_OK||data==null||data.getData()==null){ticketSaved(0);return;}
            android.net.Uri uri=data.getData();
            if(oneTime==null||!"content".equals(uri.getScheme())){ticketSaved(-1);return;}
            new Thread(()->{
                try(java.io.OutputStream out=getContentResolver().openOutputStream(uri,"wt")){
                    out.write(oneTime.getBytes(java.nio.charset.StandardCharsets.UTF_8));
                }catch(Exception error){runOnUiThread(()->{if(!isDestroyed())ticketSaved(-1);});return;}
                runOnUiThread(()->{if(!isDestroyed())ticketSaved(1);});
            }).start();
            return;
        }
        if(code==32){
            if(result!=RESULT_OK||data==null||data.getData()==null){document("","");return;}
            android.net.Uri uri=data.getData();
            if(!"content".equals(uri.getScheme())){document("","error");return;}
            new Thread(()->stageDocument(uri)).start();
            return;
        }
        if(code!=31||result!=RESULT_OK||data==null||data.getData()==null)return;
        android.net.Uri uri=data.getData();
        new Thread(()->{
            String value="";
            try(java.io.InputStream in=getContentResolver().openInputStream(uri)){
                // Only the small invitation envelope belongs here, never import documents into the form.
                byte[] buf=new byte[4096];
                int n=0,k;
                while(n<buf.length && (k=in.read(buf,n,buf.length-n))>0)n+=k;
                if(n<buf.length)value=new String(buf,0,n,java.nio.charset.StandardCharsets.UTF_8);
            }catch(Exception ignored){}
            String line=value;
            runOnUiThread(()->{if(!isDestroyed())importFile(line);});
        }).start();
    }
}
