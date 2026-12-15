/*****************************************************************************
* Macro    : m_rtf_open, m_rtf_close
* Purpose  : Open and close the RTF destination with the study page setup
*****************************************************************************/

%macro m_rtf_open(file=, title=, style=journal);
  ods escapechar = "^";
  options orientation=landscape nodate nonumber;
  title1 j=l "Study &studyid" j=r "Page ^{thispage} of ^{lastpage}";
  title2 j=c "&title";
  ods listing close;
  ods rtf file="&outpath/&file..rtf" style=&style bodytitle;
%mend m_rtf_open;

%macro m_rtf_close(footnote=);
  ods rtf close;
  ods listing;
  %if %length(&footnote) > 0 %then %do;
    %put NOTE: Output closed with footnote &footnote..;
  %end;
  title;
  footnote;
%mend m_rtf_close;
