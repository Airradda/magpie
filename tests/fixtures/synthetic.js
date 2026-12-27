// Synthetic provider-shaped fixture. The host grants only loopback HTTP.
source.enable = function (conf, settings, saved) {
    this.events = [conf.name, settings.language, saved];
};
source.disable = function () { this.events.push('disabled'); };
source.history = function () { return this.events; };
source.search = function (query) {
    if (query !== 'bird') return new ContentPager([], false);
    const pager = new ContentPager(['robin', 'raven'], true, { query });
    pager.nextPage = function () {
        return new ContentPager(['sparrow'], false, this.context);
    };
    return pager;
};
source.getVideoDetails = function (base) {
    const response = http.GET(base + '/fixture', {}, false);
    const doc = domParser.parseFromString(response.body);
    return {
        code: response.code,
        title: doc.querySelector('article h1').textContent,
        token: utility.toBase64([65, 66])
    };
};
