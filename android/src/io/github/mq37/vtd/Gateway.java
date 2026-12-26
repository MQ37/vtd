package io.github.mq37.vtd;

import android.content.Context;
import android.content.SharedPreferences;
import android.net.InetAddresses;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.ConnectException;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.NoRouteToHostException;
import java.net.SocketTimeoutException;
import java.net.URI;
import java.net.URL;
import java.net.UnknownHostException;

/** Client for the VTD HTTP gateway (remote/http). One call at a time per instance. */
final class Gateway {
    static final int OK = 0, NOT_SET = 1, INSECURE = 2, OFFLINE = 3, NO_TAILSCALE = 4, UNREACHABLE = 5,
            BAD_TOKEN = 6, BUSY = 7, DOWN = 8, TIMEOUT = 9, REJECTED = 10, NOT_VTD = 11, SERVER_ERROR = 12,
            NOTHING_HEARD = 13, MIC = 14, MIC_BLOCKED = 15, NO_FIELD = 16;

    static String message(int code) {
        switch (code) {
            case NOT_SET: return "Set up VTD first";
            case INSECURE: return "Use https:// or a Tailscale address";
            case OFFLINE: return "No internet";
            case NO_TAILSCALE: return "Tailscale is off";
            case UNREACHABLE: return "Can't reach server";
            case BAD_TOKEN: return "Wrong token";
            case BUSY: return "Server busy";
            case DOWN: return "Speech server is down";
            case TIMEOUT: return "Server took too long";
            case REJECTED: return "Recording rejected";
            case NOT_VTD: return "Not a VTD server";
            case SERVER_ERROR: return "Server error";
            case NOTHING_HEARD: return "Nothing heard";
            case MIC: return "Microphone unavailable";
            case MIC_BLOCKED: return "Microphone is blocked";
            case NO_FIELD: return "No text field";
            default: return "";
        }
    }

    /** Errors after which sending the same recording again can succeed. */
    static boolean retryable(int code) {
        return code == OFFLINE || code == NO_TAILSCALE || code == UNREACHABLE || code == BUSY || code == DOWN
                || code == TIMEOUT || code == SERVER_ERROR;
    }

    static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences("vtd", Context.MODE_PRIVATE);
    }

    /** Normalizes a server URL or throws IllegalArgumentException with a user-facing reason. */
    static String check(String raw) {
        String s = raw.trim();
        if (s.isEmpty()) throw new IllegalArgumentException("Enter the server URL");
        if (!s.contains("://")) s = "http://" + s;
        URI u;
        try {
            u = new URI(s);
        } catch (Exception e) {
            throw new IllegalArgumentException("Not a valid URL");
        }
        String scheme = u.getScheme() == null ? "" : u.getScheme().toLowerCase();
        String host = u.getHost();
        if (!scheme.equals("http") && !scheme.equals("https") || host == null)
            throw new IllegalArgumentException("Not a valid URL");
        if (u.getRawUserInfo() != null || u.getRawQuery() != null || u.getRawFragment() != null)
            throw new IllegalArgumentException("Remove the user, query or # part");
        if (scheme.equals("http") && !tailnetHost(host))
            throw new IllegalArgumentException("Plain http:// only to a Tailscale address (100.x or *.ts.net); otherwise use https://");
        String path = u.getRawPath() == null ? "" : u.getRawPath();
        while (path.endsWith("/")) path = path.substring(0, path.length() - 1);
        return scheme + "://" + host.toLowerCase() + (u.getPort() >= 0 ? ":" + u.getPort() : "") + path;
    }

    static boolean tailnetHost(String host) {
        String h = host.toLowerCase();
        if (h.startsWith("[") && h.endsWith("]")) h = h.substring(1, h.length() - 1);
        if (h.endsWith(".ts.net")) return true;
        return InetAddresses.isNumericAddress(h) && tailnet(InetAddresses.parseNumericAddress(h));
    }

    static boolean tailnet(InetAddress a) {
        byte[] b = a.getAddress();
        if (b.length == 4) return (b[0] & 0xff) == 100 && (b[1] & 0xc0) == 64;
        return b[0] == (byte) 0xfd && b[1] == 0x7a && b[2] == 0x11 && b[3] == 0x5c && b[4] == (byte) 0xa1
                && b[5] == (byte) 0xe0;
    }

    /** OFFLINE, NO_TAILSCALE (only for Tailscale URLs) or OK. Cheap; no network traffic. */
    static int network(Context c, String base) {
        ConnectivityManager cm = c.getSystemService(ConnectivityManager.class);
        if (cm.getActiveNetwork() == null) return OFFLINE;
        if (!tailnetHost(URI.create(base).getHost())) return OK;
        for (Network n : cm.getAllNetworks()) {
            NetworkCapabilities caps = cm.getNetworkCapabilities(n);
            if (caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return OK;
        }
        return NO_TAILSCALE;
    }

    static final class Result {
        final int code;
        final String text;
        final boolean backend;

        Result(int code, String text, boolean backend) {
            this.code = code;
            this.text = text;
            this.backend = backend;
        }
    }

    private final Context context;
    private final String base;
    private final String token;
    private volatile HttpURLConnection current;
    private volatile boolean cancelled;

    Gateway(Context context) {
        this.context = context.getApplicationContext();
        SharedPreferences p = prefs(context);
        this.base = p.getString("url", "");
        this.token = p.getString("token", "");
    }

    boolean configured() {
        return !base.isEmpty() && !token.isEmpty();
    }

    String base() {
        return base;
    }

    void cancel() {
        cancelled = true;
        HttpURLConnection c = current;
        if (c != null) c.disconnect();
    }

    Result health() {
        return call("GET", "/v1/health", null, 5000);
    }

    Result transcribe(byte[] wav) {
        // Ten minutes of speech decode in under a minute; leave room for a slow server.
        return call("POST", "/v1/transcribe", wav, 180000);
    }

    private Result call(String method, String path, byte[] body, int readTimeout) {
        if (!configured()) return new Result(NOT_SET, null, false);
        boolean connected = false;
        try {
            URI u = URI.create(check(base));
            if (u.getScheme().equals("http") && !literal(u.getHost())) {
                // *.ts.net over plain HTTP: every resolved address must be inside the tailnet.
                for (InetAddress a : InetAddress.getAllByName(u.getHost()))
                    if (!tailnet(a)) return new Result(INSECURE, null, false);
            }
            HttpURLConnection c = (HttpURLConnection) new URL(u + path).openConnection();
            current = c;
            if (cancelled) return new Result(OK, null, false);
            c.setInstanceFollowRedirects(false);
            c.setUseCaches(false);
            c.setConnectTimeout(5000);
            c.setReadTimeout(readTimeout);
            c.setRequestMethod(method);
            c.setRequestProperty("Authorization", "Bearer " + token);
            c.setRequestProperty("Accept", "application/json");
            if (body != null) {
                c.setDoOutput(true);
                c.setFixedLengthStreamingMode(body.length);
                c.setRequestProperty("Content-Type", "audio/wav");
                try (OutputStream out = c.getOutputStream()) {
                    connected = true;
                    out.write(body);
                }
            } else {
                c.connect();
            }
            connected = true;
            int status = c.getResponseCode();
            String error = "";
            JSONObject json = null;
            try (InputStream in = status < 400 ? c.getInputStream() : c.getErrorStream()) {
                if (in != null) {
                    String s = read(in);
                    if (!s.isEmpty()) json = new JSONObject(s);
                }
            } catch (Exception ignored) {
                // non-JSON or empty body: classified by status below
            }
            if (json != null) error = json.optString("error");
            switch (status) {
                case 200:
                    if (json == null) return new Result(NOT_VTD, null, false);
                    if (path.endsWith("health")) {
                        if (!json.optBoolean("ok")) return new Result(NOT_VTD, null, false);
                        boolean backend = json.optBoolean("backend");
                        return new Result(backend ? OK : DOWN, null, backend);
                    }
                    if (!json.has("text")) return new Result(NOT_VTD, null, false);
                    return new Result(OK, json.optString("text").trim(), true);
                case 401: return new Result(json == null ? NOT_VTD : BAD_TOKEN, null, false);
                case 429: return new Result(BUSY, null, false);
                case 503: return new Result(error.equals("backend_unavailable") ? DOWN : BUSY, null, false);
                case 504: return new Result(TIMEOUT, null, false);
                case 400: case 408: case 411: case 413: return new Result(REJECTED, null, false);
                case 404: case 405: return new Result(NOT_VTD, null, false);
                default:
                    return new Result(status >= 300 && status < 400 ? NOT_VTD : SERVER_ERROR, null, false);
            }
        } catch (IllegalArgumentException e) {
            return new Result(INSECURE, null, false);
        } catch (SocketTimeoutException e) {
            return new Result(connected ? TIMEOUT : unreachable(), null, false);
        } catch (UnknownHostException | ConnectException | NoRouteToHostException e) {
            return new Result(unreachable(), null, false);
        } catch (IOException e) {
            return new Result(connected ? SERVER_ERROR : unreachable(), null, false);
        } finally {
            HttpURLConnection c = current;
            current = null;
            if (c != null) c.disconnect();
        }
    }

    private int unreachable() {
        if (cancelled) return OK;
        int net = network(context, base);
        return net == OK ? UNREACHABLE : net;
    }

    private static boolean literal(String host) {
        return host.startsWith("[") || InetAddresses.isNumericAddress(host);
    }

    private static String read(InputStream in) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[8192];
        for (int n; (n = in.read(buf)) > 0; ) {
            out.write(buf, 0, n);
            if (out.size() > 256 * 1024) throw new IOException("response too large");
        }
        return out.toString("UTF-8");
    }
}
