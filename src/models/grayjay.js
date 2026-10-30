// Grayjay's data model constructors, kept as JavaScript so plugins see native
// prototypes and model objects never depend on the UI or browser host.
(function (root) {
    const own = (value, key) => Object.prototype.hasOwnProperty.call(value, key);
    const object = value => value && typeof value === "object" ? value : {};
    const Type = {
        Source: { Dash: "DASH", HLS: "HLS", STATIC: "Static" },
        Feed: {
            Videos: "VIDEOS", Streams: "STREAMS", Mixed: "MIXED", Live: "LIVE",
            Subscriptions: "SUBSCRIPTIONS", Shorts: "SHORTS",
        },
        Order: { Chronological: "CHRONOLOGICAL" },
        Date: {
            LastHour: "LAST_HOUR", Today: "TODAY", LastWeek: "LAST_WEEK",
            LastMonth: "LAST_MONTH", LastYear: "LAST_YEAR",
        },
        Duration: { Short: "SHORT", Medium: "MEDIUM", Long: "LONG" },
        Text: { RAW: 0, HTML: 1, MARKUP: 2, CODE: 3 },
        Chapter: { NORMAL: 0, SKIPPABLE: 5, SKIP: 6, SKIPONCE: 7 },
    };
    const Language = {
        UNKNOWN: "Unknown", ARABIC: "ar", SPANISH: "es", FRENCH: "fr", HINDI: "hi",
        INDONESIAN: "id", KOREAN: "ko", PORTUGUESE: "pt", PORTBRAZIL: "pt",
        RUSSIAN: "ru", THAI: "th", TURKISH: "tr", VIETNAMESE: "vi", ENGLISH: "en",
    };
    class ScriptException extends Error {
        constructor(type, message) {
            if (arguments.length === 1) {
                super(type);
                this.plugin_type = "ScriptException";
                this.message = type;
                this.msg = type;
            } else {
                super(message);
                this.plugin_type = type ?? "";
                this.msg = message ?? "";
            }
        }
    }
    class ScriptLoginRequiredException extends ScriptException {
        constructor(message) { super("ScriptLoginRequiredException", message); }
    }
    class LoginRequiredException extends ScriptException {
        constructor(message) { super("ScriptLoginRequiredException", message); }
    }
    class CaptchaRequiredException extends Error {
        constructor(url, body) {
            super(JSON.stringify({ plugin_type: "CaptchaRequiredException", url, body }));
            this.plugin_type = "CaptchaRequiredException";
            this.url = url;
            this.body = body;
        }
    }
    class CriticalException extends ScriptException {
        constructor(message) { super("CriticalException", message); }
    }
    class UnavailableException extends ScriptException {
        constructor(message) { super("UnavailableException", message); }
    }
    class ReloadRequiredException extends ScriptException {
        constructor(message, reloadData) {
            super("ReloadRequiredException", message);
            this.reloadData = reloadData;
        }
    }
    class AgeException extends ScriptException {
        constructor(message) { super("AgeException", message); }
    }
    class TimeoutException extends ScriptException {
        constructor(message) {
            super(message);
            this.plugin_type = "ScriptTimeoutException";
        }
    }
    class ScriptImplementationException extends ScriptException {
        constructor(message) {
            super(message);
            this.plugin_type = "ScriptImplementationException";
        }
    }
    class Thumbnail {
        constructor(url, quality) {
            this.url = url ?? "";
            this.quality = quality ?? 0;
        }
    }
    class Thumbnails {
        constructor(thumbnails) { this.sources = thumbnails ?? []; }
    }
    class PlatformID {
        constructor(platform, id, pluginId, claimType, claimFieldType) {
            this.platform = platform ?? "";
            this.pluginId = pluginId;
            this.value = id;
            this.claimType = claimType ?? 0;
            this.claimFieldType = claimFieldType ?? -1;
        }
    }
    class ResultCapabilities {
        constructor(types, sorts, filters) {
            this.types = types ?? [];
            this.sorts = sorts ?? [];
            this.filters = filters ?? [];
        }
    }
    class FilterGroup {
        constructor(name, filters, isMultiSelect, id) {
            if (!name) throw new ScriptException("No name for filter group");
            if (!filters) throw new ScriptException("No filter provided");
            this.name = name;
            this.filters = filters;
            this.isMultiSelect = isMultiSelect;
            this.id = id;
        }
    }
    class FilterCapability {
        constructor(name, value, id) {
            if (!name) throw new ScriptException("No name for filter");
            if (!value) throw new ScriptException("No filter value");
            this.name = name;
            this.value = value;
            this.id = id;
        }
    }
    class PlatformAuthorLink {
        constructor(id, name, url, thumbnail, subscribers, membershipUrl) {
            this.id = id ?? new PlatformID();
            this.name = name ?? "";
            this.url = url ?? "";
            this.thumbnail = thumbnail;
            if (subscribers) this.subscribers = subscribers;
            if (membershipUrl) this.membershipUrl = membershipUrl;
        }
    }
    class PlatformAuthorMembershipLink {
        constructor(id, name, url, thumbnail, subscribers, membershipUrl) {
            this.id = id ?? new PlatformID();
            this.name = name ?? "";
            this.url = url ?? "";
            this.thumbnail = thumbnail;
            if (subscribers) this.subscribers = subscribers;
            if (membershipUrl) this.membershipUrl = membershipUrl;
        }
    }

    class PlatformContent {
        constructor(value, contentType) {
            const obj = object(value);
            this.contentType = contentType;
            this.id = obj.id ?? new PlatformID();
            this.name = obj.name ?? "";
            this.thumbnails = obj.thumbnails ?? new Thumbnails([]);
            this.author = obj.author;
            this.datetime = obj.datetime ?? obj.uploadDate ?? 0;
            this.url = obj.url ?? "";
        }
    }
    class PlatformContentDetails {
        constructor(contentType) { this.contentType = contentType; }
    }
    class PlatformVideo extends PlatformContent {
        constructor(value) {
            const obj = object(value);
            super(obj, 1);
            this.plugin_type = "PlatformVideo";
            this.shareUrl = obj.shareUrl;
            this.duration = obj.duration ?? -1;
            this.viewCount = obj.viewCount ?? -1;
            this.playbackTime = obj.playbackTime ?? -1;
            this.playbackDate = obj.playbackDate ?? undefined;
            this.isLive = obj.isLive ?? false;
            this.isShort = !!obj.isShort;
        }
    }
    class PlatformVideoDetails extends PlatformVideo {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "PlatformVideoDetails";
            this.description = obj.description ?? "";
            this.video = obj.video ?? {};
            this.dash = obj.dash ?? null;
            this.hls = obj.hls ?? null;
            this.live = obj.live ?? null;
            this.rating = obj.rating ?? null;
            this.subtitles = Array.isArray(obj.subtitles)
                ? obj.subtitles
                : (Array.isArray(obj.live) ? obj.live : []);
            if (obj.getContentRecommendations) {
                this.getContentRecommendations = obj.getContentRecommendations;
            }
        }
    }
    class PlatformPost extends PlatformContent {
        constructor(value) {
            const obj = object(value);
            super(obj, 2);
            this.plugin_type = "PlatformPost";
            this.thumbnails = obj.thumbnails ?? [];
            this.images = obj.images ?? [];
            this.description = obj.description ?? "";
        }
    }
    class PlatformPostDetails extends PlatformPost {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "PlatformPostDetails";
            this.rating = obj.rating ?? new RatingLikes(-1);
            this.textType = obj.textType ?? 0;
            this.content = obj.content ?? "";
        }
    }
    class PlatformWeb extends PlatformContent {
        constructor(value) {
            super(object(value), 7);
            this.plugin_type = "PlatformWeb";
        }
    }
    class PlatformWebDetails extends PlatformWeb {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "PlatformWebDetails";
            this.html = obj.html;
        }
    }
    class PlatformArticle extends PlatformContent {
        constructor(value) {
            const obj = object(value);
            super(obj, 3);
            this.plugin_type = "PlatformArticle";
            this.rating = obj.rating ?? new RatingLikes(-1);
            this.summary = obj.summary ?? "";
            this.thumbnails = obj.thumbnails ?? new Thumbnails([]);
        }
    }
    class PlatformArticleDetails extends PlatformArticle {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "PlatformArticleDetails";
            this.rating = obj.rating ?? new RatingLikes(-1);
            this.segments = obj.segments ?? [];
        }
    }
    class ArticleSegment {
        constructor(type) { this.type = type; }
    }
    class ArticleTextSegment extends ArticleSegment {
        constructor(content, textType) {
            super(1);
            this.textType = textType;
            this.content = content;
        }
    }
    class ArticleImagesSegment extends ArticleSegment {
        constructor(images, caption) {
            super(2);
            this.images = images;
            this.caption = caption;
        }
    }
    class ArticleHeaderSegment extends ArticleSegment {
        constructor(content, level) {
            super(3);
            this.level = level;
            this.content = content;
        }
    }
    class ArticleNestedSegment extends ArticleSegment {
        constructor(nested) {
            super(9);
            this.nested = nested;
        }
    }
    class PlatformNestedMediaContent extends PlatformContent {
        constructor(value) {
            const obj = object(value);
            super(obj, 11);
            this.contentUrl = obj.contentUrl ?? "";
            this.contentName = obj.contentName;
            this.contentDescription = obj.contentDescription;
            this.contentProvider = obj.contentProvider;
            this.contentThumbnails = obj.contentThumbnails ?? new Thumbnails();
        }
    }
    class PlatformLockedContent extends PlatformContent {
        constructor(value) {
            const obj = object(value);
            super(obj, 70);
            this.contentName = obj.contentName;
            this.contentThumbnails = obj.contentThumbnails ?? new Thumbnails();
            this.unlockUrl = obj.unlockUrl ?? "";
            this.lockDescription = obj.lockDescription;
        }
    }
    class PlatformChannel {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "PlatformChannel";
            this.id = obj.id ?? "";
            this.name = obj.name ?? "";
            this.thumbnail = obj.thumbnail;
            this.banner = obj.banner;
            this.subscribers = obj.subscribers ?? 0;
            this.description = obj.description;
            this.url = obj.url ?? "";
            this.urlAlternatives = obj.urlAlternatives ?? [];
            this.links = obj.links ?? {};
        }
    }
    class PlatformPlaylist extends PlatformContent {
        constructor(value) {
            const obj = object(value);
            super(obj, 4);
            this.plugin_type = "PlatformPlaylist";
            this.videoCount = obj.videoCount ?? -1;
            this.thumbnail = obj.thumbnail;
        }
    }
    class PlatformPlaylistDetails extends PlatformPlaylist {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "PlatformPlaylistDetails";
            this.contents = obj.contents;
        }
    }

    class VideoSourceDescriptor {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "MuxVideoSourceDescriptor";
            this.isUnMuxed = false;
            this.videoSources = Array.isArray(value) ? value : (obj.videoSources ?? []);
        }
    }
    class MuxVideoSourceDescriptor extends VideoSourceDescriptor {}
    class UnMuxVideoSourceDescriptor {
        constructor(videoSourcesOrObject, audioSources) {
            const value = videoSourcesOrObject ?? {};
            const obj = object(value);
            this.plugin_type = "UnMuxVideoSourceDescriptor";
            this.isUnMuxed = true;
            this.videoSources = Array.isArray(value) ? value : (obj.videoSources ?? []);
            this.audioSources = Array.isArray(value) ? audioSources : (obj.audioSources ?? []);
        }
    }
    class VideoUrlSource {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "VideoUrlSource";
            this.width = obj.width ?? 0;
            this.height = obj.height ?? 0;
            this.container = obj.container ?? "";
            this.codec = obj.codec ?? "";
            this.name = obj.name ?? "";
            this.bitrate = obj.bitrate ?? 0;
            this.duration = obj.duration ?? 0;
            this.url = obj.url;
            if (obj.requestModifier) this.requestModifier = obj.requestModifier;
            this.language = obj.language;
            this.original = obj.original;
        }
    }
    class VideoUrlWidevineSource extends VideoUrlSource {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "VideoUrlWidevineSource";
            this.licenseUri = obj.licenseUri;
            if (obj.serviceCertificate) this.serviceCertificate = obj.serviceCertificate;
            if (obj.getLicenseRequestExecutor) this.getLicenseRequestExecutor = obj.getLicenseRequestExecutor;
        }
    }
    class VideoUrlRangeSource extends VideoUrlSource {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "VideoUrlRangeSource";
            this.itagId = obj.itagId ?? null;
            this.initStart = obj.initStart ?? null;
            this.initEnd = obj.initEnd ?? null;
            this.indexStart = obj.indexStart ?? null;
            this.indexEnd = obj.indexEnd ?? null;
        }
    }
    class YTVideoSource extends VideoUrlRangeSource {
        constructor(value) { super(value); }
    }
    class AudioUrlSource {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "AudioUrlSource";
            this.name = obj.name ?? "";
            this.bitrate = obj.bitrate ?? 0;
            this.container = obj.container ?? "";
            this.codec = obj.codec ?? obj.codecs ?? "";
            this.duration = obj.duration ?? 0;
            this.url = obj.url;
            this.language = obj.language ?? Language.UNKNOWN;
            if (obj.requestModifier) this.requestModifier = obj.requestModifier;
        }
    }
    class AudioUrlWidevineSource extends AudioUrlSource {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "AudioUrlWidevineSource";
            this.licenseUri = obj.licenseUri;
            if (obj.serviceCertificate) this.serviceCertificate = obj.serviceCertificate;
            if (obj.getLicenseRequestExecutor) this.getLicenseRequestExecutor = obj.getLicenseRequestExecutor;
        }
    }
    class AudioUrlRangeSource extends AudioUrlSource {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "AudioUrlRangeSource";
            this.itagId = obj.itagId ?? null;
            this.initStart = obj.initStart ?? null;
            this.initEnd = obj.initEnd ?? null;
            this.indexStart = obj.indexStart ?? null;
            this.indexEnd = obj.indexEnd ?? null;
            this.audioChannels = obj.audioChannels ?? 2;
        }
    }
    class YTAudioSource extends AudioUrlRangeSource {
        constructor(value) { super(value); }
    }
    class HLSSource {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "HLSSource";
            this.name = obj.name ?? "HLS";
            this.duration = obj.duration ?? 0;
            this.url = obj.url;
            this.priority = obj.priority ?? false;
            if (obj.language) this.language = obj.language;
            if (obj.requestModifier) this.requestModifier = obj.requestModifier;
            this.language = obj.language;
            this.original = obj.original;
        }
    }
    class HLSWidevineSource extends HLSSource {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "HLSWidevineSource";
            this.licenseUri = obj.licenseUri;
            if (obj.serviceCertificate) this.serviceCertificate = obj.serviceCertificate;
            if (obj.getLicenseRequestExecutor) this.getLicenseRequestExecutor = obj.getLicenseRequestExecutor;
        }
    }
    class DashSource {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "DashSource";
            this.name = obj.name ?? "Dash";
            this.duration = obj.duration ?? 0;
            this.url = obj.url;
            if (obj.language) this.language = obj.language;
            if (obj.requestModifier) this.requestModifier = obj.requestModifier;
            this.language = obj.language;
            this.original = obj.original;
        }
    }
    class DashWidevineSource extends DashSource {
        constructor(value) {
            const obj = object(value);
            super(obj);
            this.plugin_type = "DashWidevineSource";
            this.licenseUri = obj.licenseUri;
            if (obj.serviceCertificate) this.serviceCertificate = obj.serviceCertificate;
            if (obj.getLicenseRequestExecutor) this.getLicenseRequestExecutor = obj.getLicenseRequestExecutor;
        }
    }
    class DashManifestRawSource {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "DashRawSource";
            this.name = obj.name ?? "";
            this.bitrate = obj.bitrate ?? 0;
            this.container = obj.container ?? "";
            this.codec = obj.codec ?? "";
            this.duration = obj.duration ?? 0;
            this.url = obj.url;
            this.language = obj.language ?? Language.UNKNOWN;
            if (obj.requestModifier) this.requestModifier = obj.requestModifier;
            this.original = obj.original;
        }
    }
    class UMPSource {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "UMPSource";
            this.name = obj.name ?? "UMP";
            this.url = obj.url;
            this.ustreamerConfig = obj.ustreamerConfig;
            this.videoId = obj.videoId ?? "";
            this.isLive = obj.isLive ?? false;
            this.duration = obj.duration ?? 0;
            this.width = obj.width ?? 0;
            this.height = obj.height ?? 0;
            this.priority = obj.priority ?? false;
            this.language = obj.language;
            this.original = obj.original;
            this.clientName = obj.clientName ?? 1;
            this.clientVersion = obj.clientVersion ?? "2.20250923.08.00";
            this.osName = obj.osName ?? "Windows";
            this.osVersion = obj.osVersion ?? "10.0";
            this.videoFormats = obj.videoFormats ?? [];
            this.audioFormats = obj.audioFormats ?? [];
            this.poToken = obj.poToken;
            if (obj.requestModifier) this.requestModifier = obj.requestModifier;
        }
    }
    class DashManifestRawAudioSource {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "DashRawAudioSource";
            this.name = obj.name ?? "";
            this.bitrate = obj.bitrate ?? 0;
            this.container = obj.container ?? "";
            this.codec = obj.codec ?? "";
            this.duration = obj.duration ?? 0;
            this.url = obj.url;
            this.language = obj.language ?? Language.UNKNOWN;
            this.manifest = obj.manifest ?? null;
            if (obj.requestModifier) this.requestModifier = obj.requestModifier;
        }
    }
    class RequestModifier {
        constructor(value) { this.allowByteSkip = object(value).allowByteSkip; }
    }

    class RatingLikes {
        constructor(likes) { this.type = 1; this.likes = likes; }
    }
    class RatingLikesDislikes {
        constructor(likes, dislikes) { this.type = 2; this.likes = likes; this.dislikes = dislikes; }
    }
    class RatingScaler {
        constructor(value) { this.type = 3; this.value = value; }
    }
    class PlatformComment {
        constructor(value) {
            const obj = object(value);
            this.plugin_type = "Comment";
            this.contextUrl = obj.contextUrl ?? "";
            this.author = obj.author ?? new PlatformAuthorLink(null, "", "", null);
            this.message = obj.message ?? "";
            this.rating = obj.rating ?? new RatingLikes(0);
            this.date = obj.date ?? 0;
            this.replyCount = obj.replyCount ?? 0;
            this.context = obj.context ?? {};
            if (obj.getReplies) this.getReplies = obj.getReplies;
        }
    }
    class Comment extends PlatformComment {}

    class LiveEventPager {
        constructor(results, hasMore, context) {
            this.plugin_type = "LiveEventPager";
            this.results = results ?? [];
            this.hasMore = hasMore ?? false;
            this.context = context ?? {};
            this.nextRequest = 4000;
        }
        hasMorePagers() { return this.hasMore; }
        nextPage() { return new LiveEventPager([], false, this.context); }
    }
    class LiveEvent {
        constructor(type) { this.type = type; }
    }
    class LiveEventComment extends LiveEvent {
        constructor(name, message, thumbnail, colorName, badges) {
            super(1); this.name = name; this.message = message; this.thumbnail = thumbnail;
            this.colorName = colorName; this.badges = badges;
        }
    }
    class LiveEventEmojis extends LiveEvent {
        constructor(emojis) { super(4); this.emojis = emojis; }
    }
    class LiveEventDonation extends LiveEvent {
        constructor(amount, name, message, thumbnail, expire, colorDonation) {
            super(5); this.amount = amount; this.name = name; this.message = message ?? "";
            this.thumbnail = thumbnail; this.expire = expire; this.colorDonation = colorDonation;
        }
    }
    class LiveEventViewCount extends LiveEvent {
        constructor(viewCount) { super(10); this.viewCount = viewCount; }
    }
    class LiveEventRaid extends LiveEvent {
        constructor(targetUrl, targetName, targetThumbnail, isOutgoing) {
            super(100); this.targetUrl = targetUrl; this.targetName = targetName;
            this.targetThumbnail = targetThumbnail;
            this.isOutgoing = isOutgoing ?? true;
        }
    }

    class ContentPager {
        constructor(results, hasMore, context) {
            this.plugin_type = "ContentPager";
            this.results = results ?? [];
            this.hasMore = hasMore ?? false;
            this.context = context ?? {};
        }
        hasMorePagers() { return this.hasMore; }
        nextPage() { return new ContentPager([], false, this.context); }
    }
    class VideoPager {
        constructor(results, hasMore, context) {
            this.plugin_type = "VideoPager";
            this.results = results ?? [];
            this.hasMore = hasMore ?? false;
            this.context = context ?? {};
        }
        hasMorePagers() { return this.hasMore; }
        nextPage() { return new VideoPager([], false, this.context); }
    }
    class ChannelPager {
        constructor(results, hasMore, context) {
            this.plugin_type = "ChannelPager";
            this.results = results ?? [];
            this.hasMore = hasMore ?? false;
            this.context = context ?? {};
        }
        hasMorePagers() { return this.hasMore; }
        nextPage() { return new ChannelPager([], false, this.context); }
    }
    class PlaylistPager {
        constructor(results, hasMore, context) {
            this.plugin_type = "PlaylistPager";
            this.results = results ?? [];
            this.hasMore = hasMore ?? false;
            this.context = context ?? {};
        }
        hasMorePagers() { return this.hasMore; }
        nextPage() { return new PlaylistPager([], false, this.context); }
    }
    class CommentPager {
        constructor(results, hasMore, context) {
            this.plugin_type = "CommentPager";
            this.results = results ?? [];
            this.hasMore = hasMore ?? false;
            this.context = context ?? {};
        }
        hasMorePagers() { return this.hasMore; }
        nextPage() { return new CommentPager([], false, this.context); }
    }
    class PlaybackTracker {
        constructor(interval) { this.nextRequest = interval ?? 10000; }
        setProgress() {
            throw new ScriptImplementationException("Missing required setProgress(seconds) on PlaybackTracker");
        }
    }

    const models = {
        Type, Language, ScriptException, ScriptLoginRequiredException, LoginRequiredException,
        CaptchaRequiredException, CriticalException, UnavailableException, ReloadRequiredException,
        AgeException, TimeoutException, ScriptImplementationException,
        Thumbnail, Thumbnails, PlatformID, ResultCapabilities, FilterGroup, FilterCapability,
        PlatformAuthorLink, PlatformAuthorMembershipLink, PlatformContent, PlatformContentDetails,
        PlatformVideo, PlatformVideoDetails, PlatformPost, PlatformPostDetails,
        PlatformWeb, PlatformWebDetails, PlatformArticle, PlatformArticleDetails,
        ArticleSegment, ArticleTextSegment, ArticleImagesSegment, ArticleHeaderSegment,
        ArticleNestedSegment,
        PlatformNestedMediaContent, PlatformLockedContent, PlatformChannel, PlatformPlaylist,
        PlatformPlaylistDetails, VideoSourceDescriptor, MuxVideoSourceDescriptor,
        UnMuxVideoSourceDescriptor, VideoUrlSource, VideoUrlWidevineSource, VideoUrlRangeSource,
        YTVideoSource, AudioUrlSource, AudioUrlWidevineSource, AudioUrlRangeSource,
        YTAudioSource, HLSSource, HLSWidevineSource, DashSource, DashWidevineSource,
        DashManifestRawSource, UMPSource, DashManifestRawAudioSource, RequestModifier,
        RatingLikes, RatingLikesDislikes, RatingScaler, PlatformComment,
        Comment, LiveEventPager, LiveEvent, LiveEventComment, LiveEventEmojis,
        LiveEventDonation, LiveEventViewCount, LiveEventRaid, ContentPager, VideoPager,
        ChannelPager, PlaylistPager, CommentPager, PlaybackTracker,
    };
    for (const [name, value] of Object.entries(models)) {
        if (!own(root, name)) root[name] = value;
    }
})(globalThis);
