---
title: "Previews and properties"
weight: 50
---

Press {{< key "F3" >}} to show or hide the View inspector. It follows the active panel's
cursor without replacing the other folder panel. Supported previews include:

- Images, text and Markdown.
- PDF, documents, presentations and notebooks.
- Audio and video.
- Tables, archives and directories.

Readers apply format-specific limits. PDF viewing needs Poppler; audio and
video features need FFmpeg tools.

{{< shot src="images/fyle-preview.png" alt="Fyle showing two folders and a Markdown file in the View inspector" caption="A Markdown file in the View inspector, beside both folder panels." >}}

Properties focuses on file facts and format metadata, without a diagnostic list
of file-type guesses. Notebook filenames (`.ipynb`) identify Jupyter notebooks
even when their initial JSON sample is incomplete.

Press {{< key "Alt" "Enter" >}} to show Properties for the cursor entry. Local files can
show filesystem facts and format metadata such as image EXIF, audio tags, or
package details. Linux extended attributes can also be inspected. Properties
for remote and archive entries show facts already present in their listings;
they do not download or extract files to inspect them.

Remote files can be quick-viewed after download only when their size is known
and no larger than 8 MiB. Opening a remote file downloads a local cached copy.
Changes made to that copy are not uploaded back to the remote.

The inspector text can be selected and copied with {{< key "Ctrl" "C" >}}. In Properties, text
selection takes precedence over the panel's file-copy shortcut.
