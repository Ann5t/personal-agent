package lab.pa;

import android.Manifest;
import android.app.*;
import android.app.job.*;
import android.content.*;
import android.os.Build;
import android.content.pm.PackageManager;
import java.io.File;
import java.util.UUID;
import org.json.JSONObject;

/** Only route identifiers cross this bridge. Even an unlocked notification
 * contains no titles, prompts, source names or assistant text. */
public final class Alerts extends JobService {
    static { System.loadLibrary("reading"); }
    private static native boolean liveConnection();
    private static native String release();
    private static final String SETTINGS="alerts-"+release();
    private static native String next();
    private static final android.os.Handler timer=new android.os.Handler(android.os.Looper.getMainLooper());
    private static Runnable retry;
    private static void monitor(Context context,boolean enabled){
        if(retry!=null){timer.removeCallbacks(retry);retry=null;}
        if(!enabled)return;
        Context app=context.getApplicationContext();
        retry=new Runnable(){
            long delay=4000;
            public void run(){
                if(retry!=this || foreground || !ok(app))return;
                if(liveConnection()){trace("socket present");timer.postDelayed(this,15000);return;}
                new Thread(()->{
                    String path=new File(app.getFilesDir(),"direct").getAbsolutePath();
                    trace("recovery poll");
                    String scope=profile(path);
                    String payload=poll(app,path,scope,0);
                    if(!foreground && ok(app)){
                        long ack=display(app,payload);
                        if(ack>0)poll(app,path,scope,ack);
                    }
                    timer.post(()->{
                        if(retry==this){delay=Math.min(delay*2,300000);timer.postDelayed(this,delay);}
                    });
                },"pa-unread-recovery").start();
            }
        };
        timer.postDelayed(retry,4000);
    }
    private static native void received(long seq,String scope);
    private static native boolean open(String home,String profile,long room,long seq);
    private static native String profile(String home);
    private static native String check(String home,String scope,long received,long room,long seq);
    private static native void restoreRoute(String profile,long resultRoom,long seq);
    private static boolean recovered;
    static synchronized void restore(Context c){
        SharedPreferences p=prefs(c);
        String scope=current(c);
        if(!recovered){
            recovered=true;
            open(home(c),scope,0,0);
        }
        if(!p.contains("nonce"))return;
        if(!sameConnection(c,scope)){clear(c);return;}
        restoreRoute(scope,p.getBoolean("result",false)?p.getLong("room",0):0,p.getLong("seq",0));
    }
    private static String poll(Context c,String home,String scope,long received){
        SharedPreferences p=prefs(c);
        boolean result=sameConnection(c,scope) && p.getBoolean("result",false);
        return check(home,scope,received,result?p.getLong("room",0):0,result?p.getLong("seq",0):0);
    }
    private static String home(Context c){
        return new File(c.getFilesDir(),"direct").getAbsolutePath();
    }
    private static String current(Context c){
        return profile(home(c));
    }
    private static boolean sameConnection(Context c,String scope){
        return !scope.isEmpty() && scope.equals(prefs(c).getString("profile",""));
    }
    private static native void state(boolean active,boolean enabled,String detail);
    private static final String CHANNEL="work";
    private static final int CARD=301, JOB=302, ASK=526;
    private static boolean listening,offerOnResume;
    private static volatile boolean foreground;
    private static SharedPreferences prefs(Context c){
        return c.getSharedPreferences(SETTINGS,Context.MODE_PRIVATE);
    }
    private static NotificationManager notices(Context c){
        return c.getSystemService(NotificationManager.class);
    }
    private static boolean ok(Context c){
        if(!prefs(c).getBoolean("enabled",false))return false;
        NotificationChannel ch=notices(c).getNotificationChannel(CHANNEL);
        return notices(c).areNotificationsEnabled() && ch!=null && ch.getImportance()!=NotificationManager.IMPORTANCE_NONE;
    }
    private static String detail(Context c,boolean enabled,boolean scheduled){
        if(!prefs(c).getBoolean("enabled",false))return "关闭时，仍可在应用里查看未读消息。";
        if(!enabled)return notices(c).areNotificationsEnabled()
            ?"通知类别已关闭。点“开启”，在系统中允许“助手消息与任务结果”。"
            :"系统未允许通知。点“开启”可重新授权。";
        if(!scheduled)return "系统没能安排后台检查。请重新打开应用查看未读消息。";
        android.os.PowerManager power=c.getSystemService(android.os.PowerManager.class);
        if((Build.VERSION.SDK_INT>=28 && c.getSystemService(ActivityManager.class).isBackgroundRestricted())
            || power.isPowerSaveMode() || power.isDeviceIdleMode())
            return "系统正在限制后台活动，通知可能延迟。打开应用后可查看未读消息。";
        return "锁屏或休眠时通知可能延迟。收到通知后，看到对应消息才会标为已读。";
    }
    private static void clear(Context c){
        notices(c).cancel(CARD);
        prefs(c).edit().remove("room").remove("seq").remove("nonce").remove("profile").remove("result").apply();
        restoreRoute("",0,0);
    }
    private static synchronized long display(Context c,String value){
        try{
            JSONObject v=new JSONObject(value);
            String op=v.getString("event");
            String scope=v.optString("profile","");
            // A queued withdrawal belongs to the pairing that posted the card.
            if(op.equals("clear")){
                if(sameConnection(c,scope) && (!v.has("sequence") || v.optLong("sequence") == prefs(c).getLong("seq",0)))clear(c);
                return 0;
            }
            if(scope.isEmpty() || !scope.equals(current(c)))return 0;
            if(!sameConnection(c,scope) && prefs(c).contains("nonce"))clear(c);
            if(op.equals("offline"))trace("poll offline");
            if(op.equals("error"))trace("poll rejected");
            if(op.equals("quiet")){
                SharedPreferences p=prefs(c);
                if(p.getBoolean("result",false)){
                    JSONObject status=v.optJSONObject("result_notice");
                    if(status!=null && status.optLong("room")==p.getLong("room",0)
                       && status.optLong("seq")==p.getLong("seq",0) && !status.optBoolean("unread",true))clear(c);
                }else if(v.optLong("pending",0)!=p.getLong("seq",0))clear(c);
                return 0;
            }
            if(op.equals("revoked")){
                clear(c);
                return 0;
            }
            if(!op.equals("attention") || foreground || !ok(c))return 0;
            long room=v.getLong("target"),seq=v.getLong("sequence");
            SharedPreferences p=prefs(c);
            // The live socket and a delayed job may offer the same card even
            // after its tap has cleared the notification while offline.
            if(seq<=0 || room<=0)return 0;
            if(seq==p.getLong("seq",0) || (scope.equals(p.getString("tappedProfile",""))
                && seq==p.getLong("tappedSeq",0)))return seq;
            String label="discovery".equals(v.optString("kind"))?"助手有新消息":
                "result".equals(v.optString("kind"))?"跟进有新结果":
                "failed".equals(v.optString("kind"))?"回复未完成":"回复已完成";
            String nonce=UUID.randomUUID().toString();
            Intent intent=new Intent(c,ChatActivity.class)
                .setAction("lab.pa.OPEN."+nonce)
                .setFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .putExtra("notice",nonce);
            PendingIntent start=PendingIntent.getActivity(c,CARD,intent,PendingIntent.FLAG_UPDATE_CURRENT|PendingIntent.FLAG_IMMUTABLE);
            Notification notice=new Notification.Builder(c,CHANNEL)
                .setSmallIcon(R.drawable.pa_mark).setContentTitle(label)
                .setContentText("点按返回对话").setVisibility(Notification.VISIBILITY_PRIVATE)
                .setContentIntent(start).setAutoCancel(true).setOnlyAlertOnce(true).build();
            boolean result="result".equals(v.optString("kind"));
            // An immediate process death must not leave a card with no route.
            if(!p.edit().putString("profile",scope).putLong("room",room).putLong("seq",seq)
                .putBoolean("result",result).putString("nonce",nonce).commit()){
                clear(c);
                return 0;
            }
            try{notices(c).notify(CARD,notice);}
            catch(RuntimeException denied){clear(c);throw denied;}
            trace("notification submitted");
            restoreRoute(scope,result?room:0,seq);
            return seq;
        }catch(Exception denied){trace("display failed "+denied.getClass().getSimpleName());return 0;}
    }
    static synchronized void route(Context c,Intent intent){
        if(intent==null || !intent.hasExtra("notice"))return;
        SharedPreferences p=prefs(c);
        String nonce=p.getString("nonce",null);
        String tapped=intent.getStringExtra("notice");
        intent.removeExtra("notice");
        if(nonce==null || !nonce.equals(tapped) || !sameConnection(c,current(c))){
            if(nonce!=null && nonce.equals(tapped))clear(c);
            if((intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY)==0)
                android.widget.Toast.makeText(c,"这条通知已失效，请在原连接中查看。",android.widget.Toast.LENGTH_SHORT).show();
            return;
        }
        String profile=p.getString("profile","");
        long seq=p.getLong("seq",0);
        if(!open(home(c),profile,p.getLong("room",0),seq)){
            android.widget.Toast.makeText(c,"无法保存跳转位置，请保持应用打开。",android.widget.Toast.LENGTH_SHORT).show();
        }else if(!liveConnection()){
            // A settings page can cover the editor's offline hint. Leave
            // that page intact until the server confirms the destination.
            Context app=c.getApplicationContext();
            timer.postDelayed(()->{
                if(foreground && !liveConnection() && seq==p.getLong("tappedSeq",0)
                    && profile.equals(current(app)))
                    android.widget.Toast.makeText(app,"重连后将打开通知中的消息。",android.widget.Toast.LENGTH_SHORT).show();
            },1200);
        }
        p.edit().putString("tappedProfile",profile).putLong("tappedSeq",seq).apply();
        clear(c);
    }
    static synchronized void visibility(Context ctx,boolean active){
        Context c=ctx.getApplicationContext();
        foreground=active;
        trace(active?"foreground":"background");
        boolean yes=ok(c);
        monitor(c,yes && !active);
        if(prefs(c).contains("nonce") && !sameConnection(c,current(c)))clear(c);
        if(!listening && yes){
            listening=true;
            Thread thread=new Thread(()->{
                while(true){
                    String message=next();
                    synchronized(Alerts.class){
                        long seq=display(c,message);
                        if(seq>0)received(seq,prefs(c).getString("profile",prefs(c).getString("tappedProfile","")));
                    }
                }
            },"pa-notifications");
            thread.setDaemon(true);
            thread.start();
        }
        JobScheduler jobs=c.getSystemService(JobScheduler.class);
        boolean scheduled=true;
        if(active || !yes)jobs.cancel(JOB+1);
        else if(jobs.getPendingJob(JOB+1)==null){
            JobInfo wake=new JobInfo.Builder(JOB+1,new ComponentName(c,Alerts.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setMinimumLatency(12000).setOverrideDeadline(45000).build();
            scheduled=schedule(jobs,wake);
        }
        if(!yes){
            if(jobs.getPendingJob(JOB)!=null)jobs.cancel(JOB);
            clear(c);
        }else if(jobs.getPendingJob(JOB)==null){
            JobInfo job=new JobInfo.Builder(JOB,new ComponentName(c,Alerts.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setPeriodic(JobInfo.getMinPeriodMillis()).build();
            scheduled=schedule(jobs,job) && scheduled;
        }
        state(active,yes,detail(c,yes,scheduled));
    }
    static void refresh(Activity a){
        visibility(a,true);
        if(offerOnResume)firstConnection(a);
        // Some Android containers publish notification permission after the callback.
        a.getWindow().getDecorView().postDelayed(()->{
            if(!a.isDestroyed() && foreground){
                visibility(a,true);
                a.getWindow().getDecorView().invalidate();
            }
        },600);
    }
    // Only an authenticated session needs notifications. Never re-prompt on
    // reconnect or overwrite a previous decision, including an explicit opt-out.
    static void firstConnection(Activity a){
        offerOnResume=false;
        if(prefs(a).contains("enabled"))return;
        if(!foreground || a.isFinishing() || a.isDestroyed()){
            offerOnResume=true;
            return;
        }
        enable(a,false);
    }
    static void toggle(Activity a){
        if(ok(a)){
            prefs(a).edit().putBoolean("enabled",false).apply();
            visibility(a,foreground);
            return;
        }
        enable(a,true);
    }
    private static void enable(Activity a,boolean manual){
        NotificationManager manager=notices(a);
        // "enabled" is the app preference. ok() also checks the actual OS
        // decision and channel, including changes made while we were away.
        boolean asked=prefs(a).getBoolean("asked",false);
        prefs(a).edit().putBoolean("enabled",true).apply();
        manager.createNotificationChannel(new NotificationChannel(CHANNEL,"助手消息与任务结果",NotificationManager.IMPORTANCE_DEFAULT));
        if(Build.VERSION.SDK_INT>=33 && a.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)!=PackageManager.PERMISSION_GRANTED
            && (!asked || a.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))){
            prefs(a).edit().putBoolean("asked",true).apply();
            a.requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS},ASK);
            return;
        }
        if(manual && !ok(a)){
            boolean channel=manager.areNotificationsEnabled();
            Intent intent=new Intent(channel ? android.provider.Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS
                                             : android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE,a.getPackageName());
            if(channel)intent.putExtra(android.provider.Settings.EXTRA_CHANNEL_ID,CHANNEL);
            try{a.startActivity(intent);}
            catch(ActivityNotFoundException | SecurityException unavailable){
                android.widget.Toast.makeText(a,"请在系统设置中允许本应用发送通知。",android.widget.Toast.LENGTH_SHORT).show();
            }
        }
        visibility(a,foreground);
    }
    static void permission(Activity a,int id,boolean granted){
        if(id!=ASK)return;
        // Some containers update the system grant after this callback.
        // Re-read it instead of presenting a stale denial or changing focus.
        visibility(a,foreground);
        a.getWindow().getDecorView().postDelayed(()->{
            if(a.isDestroyed())return;
            visibility(a,foreground);
            a.getWindow().getDecorView().invalidate();
            if(foreground && !granted && !ok(a))
                android.widget.Toast.makeText(a,"通知未开启，可在应用设置中重新开启。",android.widget.Toast.LENGTH_SHORT).show();
        },800);
    }
    // The delayed and periodic jobs can overlap. Finish each on the main
    // thread, and never let a cancelled job finish its replacement.
    private final java.util.concurrent.ConcurrentMap<Integer,JobParameters> live =
        new java.util.concurrent.ConcurrentHashMap<>();
    private static void trace(String event){
        android.util.Log.i("PAAlerts",event);
    }
    private static boolean schedule(JobScheduler jobs,JobInfo job){
        try{
            int result=jobs.schedule(job);
            trace("schedule "+job.getId()+" result "+result);
            return result==JobScheduler.RESULT_SUCCESS;
        }catch(RuntimeException failure){
            trace("schedule failed "+failure.getClass().getSimpleName());
            return false;
        }
    }
    @Override public boolean onStartJob(JobParameters job){
        if(foreground || !ok(this))return false;
        int id=job.getJobId();
        live.put(id,job);
        trace("started "+id);
        new Thread(()->{
            try{
                String path=new File(getFilesDir(),"direct").getAbsolutePath();
                String scope=profile(path);
                String data=poll(this,path,scope,0);
                if(live.get(id)!=job || foreground || !ok(this))return;
                long ack=display(this,data);
                if(ack>0 && live.get(id)==job)poll(this,path,scope,ack);
            }finally{
                timer.post(()->{
                    if(live.remove(id,job))jobFinished(job,false);
                });
            }
        },"pa-unread").start();
        return true;
    }
    @Override public boolean onStopJob(JobParameters job){
        boolean interrupted=live.remove(job.getJobId(),job);
        trace("stopped "+job.getJobId());
        return interrupted && job.getJobId()==JOB+1 && !foreground && ok(this);
    }
}
