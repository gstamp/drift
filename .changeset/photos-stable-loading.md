---
default: patch
---

# keep Photos view rows steady while photos load

Photos view now reads image dimensions in the background and lays out only complete day groups, so rows no longer jump around as thumbnails arrive. The timeline layout is also cached between thumbnail redraws.
