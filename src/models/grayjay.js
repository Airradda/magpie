// Grayjay's data model constructors, kept as JavaScript so plugins see native
// prototypes and model objects never depend on the UI or browser host.
(function (root) {
    const own = (value, key) => Object.prototype.hasOwnProperty.call(value, key);
    const object = value => value && typeof value === "object" ? value : {};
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
            this.name = name;
            this.filters = filters ?? [];
            this.isMultiSelect = isMultiSelect ?? false;
            this.id = id;
        }
    }
    class FilterCapability {
        constructor(name, value, id) {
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
            if (subscribers !== undefined && subscribers !== null) this.subscribers = subscribers;
            if (membershipUrl !== undefined && membershipUrl !== null) this.membershipUrl = membershipUrl;
        }
    }
    class PlatformAuthorMembershipLink extends PlatformAuthorLink {}

    class PlatformContent {
        constructor(value, contentType) {
            const obj = object(value);
            this.contentType = contentType;
            this.id = obj.id ?? new PlatformID();
            this.name = obj.name ?? "";
            this.thumbnails = obj.thumbnails;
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
            this.isLive = obj.isLive ?? false;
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
            this.subtitles = obj.subtitles ?? obj.live ?? [];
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
            this.videoCount = obj.videoCount ?? 0;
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
            this.audioSources = Array.isArray(value) ? (audioSources ?? []) : (obj.audioSources ?? []);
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
            this.language = obj.language ?? "Unknown";
            if (obj.requestModifier) this.requestModifier = obj.requestModifier;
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
        nextPage() { return this; }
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
        constructor(targetUrl, targetName, targetThumbnail) {
            super(100); this.targetUrl = targetUrl; this.targetName = targetName;
            this.targetThumbnail = targetThumbnail;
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
        nextPage() { return this; }
    }
    class VideoPager extends ContentPager {
        constructor(results, hasMore, context) { super(results, hasMore, context); this.plugin_type = "VideoPager"; }
    }
    class ChannelPager extends ContentPager {
        constructor(results, hasMore, context) { super(results, hasMore, context); this.plugin_type = "ChannelPager"; }
    }
    class PlaylistPager extends ContentPager {
        constructor(results, hasMore, context) { super(results, hasMore, context); this.plugin_type = "PlaylistPager"; }
    }
    class CommentPager extends ContentPager {
        constructor(results, hasMore, context) { super(results, hasMore, context); this.plugin_type = "CommentPager"; }
    }
    class PlaybackTracker {
        constructor(interval) { this.nextRequest = interval ?? 10000; }
        setProgress() { throw new Error("Missing required setProgress(seconds) on PlaybackTracker"); }
    }

    const models = {
        Thumbnail, Thumbnails, PlatformID, ResultCapabilities, FilterGroup, FilterCapability,
        PlatformAuthorLink, PlatformAuthorMembershipLink, PlatformContent, PlatformContentDetails,
        PlatformVideo, PlatformVideoDetails, PlatformPost, PlatformPostDetails,
        PlatformNestedMediaContent, PlatformLockedContent, PlatformChannel, PlatformPlaylist,
        PlatformPlaylistDetails, VideoSourceDescriptor, MuxVideoSourceDescriptor,
        UnMuxVideoSourceDescriptor, VideoUrlSource, VideoUrlRangeSource, YTVideoSource,
        AudioUrlSource, AudioUrlRangeSource, YTAudioSource, HLSSource, DashSource,
        RequestModifier, RatingLikes, RatingLikesDislikes, RatingScaler, PlatformComment,
        Comment, LiveEventPager, LiveEvent, LiveEventComment, LiveEventEmojis,
        LiveEventDonation, LiveEventViewCount, LiveEventRaid, ContentPager, VideoPager,
        ChannelPager, PlaylistPager, CommentPager, PlaybackTracker,
    };
    for (const [name, value] of Object.entries(models)) {
        if (!own(root, name)) root[name] = value;
    }
})(globalThis);
