// Reference-bank batch (bank_photos.py via hdr_ps.sh PS_JSX=batch_bank.jsx): like batch_hdr.jsx for SDR raws, plus
// ZIP-compressed 16-bit ProPhoto TIFFs (column 4 = "zip"; anything else = uncompressed) and a cache purge every 10
// renders so Photoshop's RAM stays flat over thousands of renders. Skips outputs that exist, so a rerun resumes.
(function () {
    var root = "@ROOT@";
    var log = new File(root + "batch.log");
    log.open("a");
    var mf = new File(root + "manifest.txt");
    if (!mf.open("r")) { log.writeln("no manifest"); log.close(); return "no manifest"; }
    var lines = [];
    while (!mf.eof) { var l = mf.readln(); if (l.length > 0) lines.push(l); }
    mf.close();
    var prev = app.displayDialogs;
    app.displayDialogs = DialogModes.NO;
    var ok = 0, bad = 0, done = 0;
    for (var i = 0; i < lines.length; i++) {
        var parts = lines[i].split("\t");
        var src = new File(parts[0]), dst = new File(parts[1]);
        if (dst.exists) { ok++; continue; }
        try {
            var o = new CameraRAWOpenOptions();
            o.settings = CameraRAWSettingsType.SELECTEDIMAGE;
            o.colorSpace = ColorSpaceType.PROPHOTORGB;
            o.bitsPerChannel = BitsPerChannelType.SIXTEEN;
            if (parts.length > 2 && parts[2] == "min") o.size = CameraRAWSize.MINIMUM;
            var doc = app.open(src, o);
            var t = new TiffSaveOptions();
            t.embedColorProfile = true;
            t.imageCompression = (parts.length > 3 && parts[3] == "zip") ? TIFFEncoding.TIFFZIP : TIFFEncoding.NONE;
            doc.saveAs(dst, t, true);
            doc.close(SaveOptions.DONOTSAVECHANGES);
            ok++; done++;
            if (done % 10 == 0) { try { app.purge(PurgeTarget.ALLCACHES); } catch (e2) {} }
        } catch (e) {
            bad++;
            log.writeln("fail " + parts[0] + ": " + e);
            try { while (app.documents.length > 0) app.activeDocument.close(SaveOptions.DONOTSAVECHANGES); } catch (e3) {}
        }
    }
    app.displayDialogs = prev;
    log.writeln("batch done ok " + ok + " bad " + bad);
    log.close();
    return "ok " + ok + " bad " + bad;
})();
