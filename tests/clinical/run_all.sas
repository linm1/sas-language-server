/*****************************************************************************
* Study    : XYZ-101
* Program  : run_all.sas
* Purpose  : Run the SDTM, ADaM and TLF programs in dependency order
*****************************************************************************/

%include "setup.sas";

/* Include every program of one folder, stopping when SAS reports an error */
%macro runstep(folder=, programs=);
  %local i pgm;
  %let i = 1;
  %let pgm = %scan(&programs, &i, %str( ));
  %do %while (%length(&pgm) > 0);
    %put NOTE: Running &folder/&pgm..sas;
    %include "&folder/&pgm..sas" / source2;
    %if &syscc > 4 %then %do;
      %put NOTE: Stopped after &pgm with return code &syscc..;
      %return;
    %end;
    %let i = %eval(&i + 1);
    %let pgm = %scan(&programs, &i, %str( ));
  %end;
%mend runstep;

%runstep(folder=sdtm, programs=dm ex vs ae lb cm ds mh suppqual sv ts);
%runstep(folder=adam, programs=adsl adae adlb adtte advs adex adcm admh adhr);
%runstep(folder=tlf, programs=t_demog t_disposition t_medhist t_exposure t_conmed);
%runstep(folder=tlf, programs=t_km_summary f_km_plot t_ae_overview t_ae_soc_pt);
%runstep(folder=tlf, programs=t_lab_shift t_vitals l_ae_listing l_deaths);
%runstep(folder=tlf, programs=l_lab_abnormal qc_counts);
