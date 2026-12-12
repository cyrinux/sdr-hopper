// SPDX-License-Identifier: GPL-3.0-or-later
// sdr-hopper settings for the bundled tar1090 map (Home Assistant ingress
// panel "Avions"). Loaded after tar1090's defaults.js.

// OpenStreetMap's tile servers block requests from pages like this one
// (403 "Access blocked"), so the default base layer is CARTO dark, with the
// ESRI layers as alternatives. OpenStreetMap stays in the layer list but is
// not the default. A layer picked in the map is remembered by the browser.
MapType_tar1090 = "carto_dark_all";

// tar1090 only offers the CARTO layers when a key is set. The public
// basemaps.cartocdn.com raster tiles need no key and ignore the parameter.
carto_api_key = "none";

PageName = "Avions";
