import type { ToolItem } from "../types";

export const tools: ToolItem[] = [
  {
    id: "video",
    title: "视频转换",
    formats: ["MP4", "MKV", "WEBM", "GIF"],
    description: "使用本地 FFmpeg 处理视频格式。",
  },
  {
    id: "image",
    title: "图片转换",
    formats: ["PNG", "JPG", "WEBP", "AVIF", "SVG", "EPS", "PSD", "HEIC", "GIF", "BMP", "TIFF", "ICO", "PDF"],
    description: "使用 ImageMagick、Vips、Resvg 多后端转换，支持 SVG/EPS/PSD/HEIC 等格式。",
  },
  {
    id: "document",
    title: "文档转换",
    formats: [
      "MD",
      "HTML",
      "DOCX",
      "ODT",
      "RTF",
      "EPUB",
      "TXT",
      "PDF",
      "LATEX",
      "IPYNB",
      "RST",
      "PPTX",
      "DOC",
      "XLSX",
      "ODS",
      "CSV",
      "PPT",
      "ODP",
    ],
    description: "处理各种文档格式（需安装插件）。",
    pluginTools: ["pandoc", "calibre", "libreoffice"],
  },
  {
    id: "archive",
    title: "压缩工具",
    formats: ["ZIP", "7Z", "TAR"],
    description: "使用 7-Zip 将选中的文件压缩成归档。",
  },
];
