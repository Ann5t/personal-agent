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
    private static native void open(long room,long seq);
    private static native String profile(String home);
    private static native String check(String home,String scope,long received,long room,long seq);
    private static native void restoreRoute(String profile,long resultRoom,long seq);
    static synchronized void restore(Context c){
        SharedPreferences p=prefs(c);
        if(!p.contains("nonce"))return;
        String scope=current(c);
        if(!sameConnection(c,scope)){clear(c);return;}
        restoreRoute(scope,p.getBoolean("result",false)?p.getLong("room",0):0,p.getLong("seq",0));
    }
    private static String poll(Context c,String home,String scope,long received){
        SharedPreferences p=prefs(c);
        boolean result=sameConnection(c,scope) && p.getBoolean("result",false);
        return check(home,scope,received,result?p.getLong("room",0):0,result?p.getLong("seq",0):0);
    }
    private static String current(Context c){
        return profile(new File(c.getFilesDir(),"direct").getAbsolutePath());
    }
    private static boolean sameConnection(Context c,String scope){
        return !scope.isEmpty() && scope.equals(prefs(c).getString("profile",""));
    }
    private static native void state(boolean active,boolean enabled);
    private static final String CHANNEL="work";
    private static final int CARD=301, JOB=302, ASK=526;
    private static boolean listening;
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
            if(!op.equals("attention") || !ok(c))return 0;
            long room=v.getLong("target"),seq=v.getLong("sequence");
            if(seq==prefs(c).getLong("seq",0))return seq;
            String label="discovery".equals(v.optString("kind"))?"助手有新消息":
                "result".equals(v.optString("kind"))?"跟进有新结果":
                "failed".equals(v.optString("kind"))?"回复未完成":"回复已完成";
            String nonce=UUID.randomUUID().toString();
            Intent intent=new Intent(c,ChatActivity.class)
                .setFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .putExtra("notice",nonce);
            PendingIntent start=PendingIntent.getActivity(c,CARD,intent,PendingIntent.FLAG_UPDATE_CURRENT|PendingIntent.FLAG_IMMUTABLE);
            Notification notice=new Notification.Builder(c,CHANNEL)
                .setSmallIcon(R.drawable.pa_mark).setContentTitle(label)
                .setContentText("点按返回对话").setVisibility(Notification.VISIBILITY_PRIVATE)
                .setContentIntent(start).setAutoCancel(true).setOnlyAlertOnce(true).build();
            notices(c).notify(CARD,notice);
            trace("notification submitted");
            boolean result="result".equals(v.optString("kind"));
            prefs(c).edit().putString("profile",scope).putLong("room",room).putLong("seq",seq)
                .putBoolean("result",result).putString("nonce",nonce).apply();
            restoreRoute(scope,result?room:0,seq);
            return seq;
        }catch(Exception denied){trace("display failed "+denied.getClass().getSimpleName());return 0;}
    }
    static synchronized void route(Context c,Intent intent){
        SharedPreferences p=prefs(c);
        String nonce=p.getString("nonce",null);
        if(nonce!=null && !sameConnection(c,current(c))){clear(c);return;}
        if(nonce!=null && intent!=null && nonce.equals(intent.getStringExtra("notice"))){
            open(p.getLong("room",0),p.getLong("seq",0));
            intent.removeExtra("notice");
            clear(c);
        }
    }
    static synchronized void visibility(Context ctx,boolean active){
        Context c=ctx.getApplicationContext();
        foreground=active;
        trace(active?"foreground":"background");
        boolean yes=ok(c);
        monitor(c,yes && !active);
        if(prefs(c).contains("nonce") && !sameConnection(c,current(c)))clear(c);
        state(active,yes);
        if(!listening && yes){
            listening=true;
            Thread thread=new Thread(()->{
                while(true){
                    String message=next();
                    synchronized(Alerts.class){
                        long seq=display(c,message);
                        if(seq>0)received(seq,prefs(c).getString("profile",""));
                    }
                }
            },"pa-notifications");
            thread.setDaemon(true);
            thread.start();
        }
        JobScheduler jobs=c.getSystemService(JobScheduler.class);
        if(active || !yes)jobs.cancel(JOB+1);
        else if(jobs.getPendingJob(JOB+1)==null){
            JobInfo wake=new JobInfo.Builder(JOB+1,new ComponentName(c,Alerts.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setMinimumLatency(12000).setOverrideDeadline(45000).build();
            schedule(jobs,wake);
        }
        if(!yes){
            if(jobs.getPendingJob(JOB)!=null)jobs.cancel(JOB);
            clear(c);
        }else if(jobs.getPendingJob(JOB)==null){
            JobInfo job=new JobInfo.Builder(JOB,new ComponentName(c,Alerts.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setPeriodic(JobInfo.getMinPeriodMillis()).build();
            schedule(jobs,job);
        }
    }
    static void refresh(Activity a){
        visibility(a,true);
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
        if(!foreground || a.isFinishing() || a.isDestroyed() || prefs(a).contains("enabled"))return;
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
                android.widget.Toast.makeText(a,"仍可在应用里查看未读消息。",android.widget.Toast.LENGTH_SHORT).show();
        },800);
    }
    // The delayed and periodic jobs can overlap. Finish each on the main
    // thread, and never let a cancelled job finish its replacement.
    private final java.util.concurrent.ConcurrentMap<Integer,JobParameters> live =
        new java.util.concurrent.ConcurrentHashMap<>();
    private static void trace(String event){
        android.util.Log.i("PAAlerts",event);
    }
    private static void schedule(JobScheduler jobs,JobInfo job){
        try{
            trace("schedule "+job.getId()+" result "+jobs.schedule(job));
        }catch(RuntimeException failure){
            trace("schedule failed "+failure.getClass().getSimpleName());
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
        live.remove(job.getJobId(),job);
        trace("stopped "+job.getJobId());
        return false;
    }
}
